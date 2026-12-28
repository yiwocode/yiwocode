//! Review a host target, then explicitly create a private session without a task.
#[cfg(test)]
mod tests;
mod title;

use super::{
    Action, Agent, Error, Event, Frame, Key, Project, Wire, edit, key, projects, tr, wrap,
};
use crate::tui::navigation::{Workspace, command_id};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::tui) struct Model {
    pub(in crate::tui) service_revision: Option<u64>,
    pub(in crate::tui) id: String,
    pub(in crate::tui) inputs: Vec<String>,
    pub(in crate::tui) efforts: Vec<String>,
    default_effort: String,
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
struct Profile {
    #[serde(rename = "serviceRevision", skip_serializing_if = "Option::is_none")]
    service_revision: Option<u64>,
    slot: u8,
    revision: u64,
    name: String,
    model: String,
    effort: String,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
enum Status {
    Ready,
    Missing,
    MissingModel,
    SignedOut,
    UnsupportedLogin,
    Unsupported,
    #[serde(other)]
    Unavailable,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Catalog {
    grok_host: Option<yiwocode_protocol::native::GrokHost>,
    #[serde(default)]
    agy_role_check_failed: bool,
    #[serde(default)]
    agy_agents: Vec<yiwocode_protocol::native::host::AgyAgent>,
    #[serde(default)]
    workspace_tools: bool,
    host: String,
    root: String,
    workspace_id: String,
    git: bool,
    can_manage: bool,
    status: Status,
    version: Option<String>,
    profile_revision: Option<u64>,
    models: Vec<Model>,
    profiles: Vec<Profile>,
}

impl Catalog {
    fn decode(raw: &[u8], workspace: &str, agent: Agent) -> Result<Self, Error> {
        let mut data: Self = yiwocode_protocol::http::decode(1, raw)?;
        let label =
            |s: &str| !s.trim().is_empty() && s.len() <= 512 && !s.chars().any(char::is_control);
        if !yiwocode_protocol::native::host::AgyAgent::valid_list(&data.agy_agents)
            || (data.agy_role_check_failed && !data.agy_agents.is_empty())
            || ((data.agy_role_check_failed || !data.agy_agents.is_empty())
                && (agent != Agent::Agy || data.status != Status::Ready))
            || data.grok_host.is_some() && (agent != Agent::Grok || !data.can_manage)
            || data.workspace_id != workspace
            || !label(&data.host)
            || data.root.is_empty()
            || data.root.len() > 4096
            || data.root.chars().any(char::is_control)
            || data.version.as_deref().is_some_and(|v| !label(v))
            || (agent == Agent::Acp && data.status == Status::Ready)
                != data.profile_revision.is_some()
            || data
                .profile_revision
                .is_some_and(|r| !(1..=9_007_199_254_740_991).contains(&r))
            || data.profiles.len() > 2
            || data.models.len() > 512
            || data.profiles.iter().any(|p| {
                !(1..=2).contains(&p.slot)
                    || p.revision == 0
                    || !projects::valid_name(&p.name)
                    || !label(&p.model)
                    || !label(&p.effort)
            })
            || data.models.iter().any(|m| {
                !label(&m.id)
                    || m.inputs.len() > 3
                    || !m.inputs.iter().any(|i| i == "text")
                    || !m
                        .inputs
                        .iter()
                        .all(|i| matches!(i.as_str(), "text" | "image" | "audio"))
                    || m.efforts.len() > 64
                    || !m.efforts.contains(&m.default_effort)
                    || !m.efforts.iter().all(|e| label(e))
            })
            || data.status == Status::Ready && data.models.is_empty()
        {
            return Err(Error::Protocol);
        }
        data.profiles.sort_by_key(|row| row.slot);
        if data.profiles.windows(2).any(|p| p[0].slot == p[1].slot) {
            return Err(Error::Protocol);
        }
        if agent != Agent::Codex {
            let valid = match data.models.as_slice() {
                [] => data.status != Status::Ready,
                models if matches!(agent, Agent::Pi | Agent::Rpi) => {
                    data.status == Status::Ready
                        && models.iter().enumerate().all(|(i, model)| {
                            (model.inputs == ["text"] || model.inputs == ["text", "image"])
                                && (model
                                    .service_revision
                                    .is_some_and(|r| (2..=9_007_199_254_740_991).contains(&r))
                                    || (agent == Agent::Rpi && model.service_revision.is_none()))
                                && !models[..i].iter().any(|m| m.id == model.id)
                                && model.efforts.iter().enumerate().all(|(j, level)| {
                                    crate::tui::valid_rpi_target(&model.id, level)
                                        && !model.efforts[..j].contains(level)
                                })
                        })
                }
                models if agent == Agent::Agy => {
                    data.status == Status::Ready
                        && models.iter().enumerate().all(|(i, m)| {
                            m.inputs == ["text"]
                                && m.service_revision.is_none()
                                && m.efforts.len() <= 2
                                && m.efforts.iter().any(|e| e == "default")
                                && !models[..i].iter().any(|other| other.id == m.id)
                                && m.efforts.iter().enumerate().all(|(j, level)| {
                                    crate::tui::valid_agy_target(&m.id, level)
                                        && !m.efforts[..j].contains(level)
                                })
                        })
                }
                models if agent == Agent::Grok => {
                    data.status == Status::Ready
                        && models.iter().enumerate().all(|(i, m)| {
                            m.service_revision.is_none()
                                && m.inputs == ["text"]
                                && m.default_effort == "default"
                                && m.efforts.first() == Some(&m.default_effort)
                                && m.efforts.iter().enumerate().all(|(j, level)| {
                                    crate::tui::valid_grok_target(&m.id, level)
                                        && !m.efforts[..j].contains(level)
                                })
                                && !models[..i].iter().any(|v| v.id == m.id)
                        })
                }
                [model] => {
                    data.status == Status::Ready
                        && model.inputs == ["text"]
                        && (model.efforts.len() == 1 || agent == Agent::Claude)
                        && match agent {
                            Agent::Acp => {
                                crate::tui::valid_acp_target(&model.id, &model.default_effort)
                            }
                            Agent::Claude => {
                                model.default_effort == "default"
                                    && model.efforts.iter().enumerate().all(|(i, e)| {
                                        crate::tui::valid_claude_target(&model.id, e)
                                            && !model.efforts[..i].contains(e)
                                    })
                                    && crate::tui::valid_claude_target(
                                        &model.id,
                                        &model.default_effort,
                                    )
                            }
                            Agent::Pi | Agent::Rpi | Agent::Codex | Agent::Grok | Agent::Agy => {
                                false
                            }
                        }
                }
                _ => false,
            };
            if !valid || !data.profiles.is_empty() {
                return Err(Error::Protocol);
            }
        }
        Ok(data)
    }

    fn default_profile(&self, agent: Agent) -> Option<Profile> {
        let model = self.models.first()?;
        (self.status == Status::Ready).then(|| Profile {
            slot: 0,
            service_revision: if agent == Agent::Codex {
                model.service_revision
            } else {
                None
            },
            revision: if agent == Agent::Codex {
                0
            } else {
                model
                    .service_revision
                    .or(self.profile_revision)
                    .unwrap_or(0)
            },
            name: agent.name().into(),
            model: model.id.clone(),
            effort: model.default_effort.clone(),
        })
    }

    fn supports(&self, row: &Profile) -> bool {
        self.status == Status::Ready
            && self.profile_revision.is_none_or(|r| r == row.revision)
            && self.models.iter().any(|m| {
                m.id == row.model
                    && (if row.slot != 0 || row.revision == 0 {
                        m.service_revision == row.service_revision
                    } else {
                        m.service_revision.is_none_or(|r| r == row.revision)
                    })
                    && m.efforts.contains(&row.effort)
            })
    }

    fn saved(&self, slot: u8) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.slot == slot)
    }

    fn description(&self, agent: Agent) -> &'static str {
        if agent == Agent::Acp {
            return if self.status == Status::Ready {
                tr("Ready", "就绪")
            } else {
                tr(
                    "Check the host ACP program, peer and model. Press r to recheck.",
                    "请检查主机上的 ACP 程序、对端和模型，按 r 重新检测。",
                )
            };
        }
        if agent == Agent::Grok {
            return match self.status {
                Status::Ready => tr("Ready", "就绪"),
                Status::SignedOut | Status::UnsupportedLogin => tr(
                    "Run grok login on the host, then press r.",
                    "请在主机上运行 grok login，再按 r 重新检测。",
                ),
                _ => tr(
                    "Check Grok on the host and press r.",
                    "请检查主机上的 Grok，再按 r 重新检测。",
                ),
            };
        }
        if agent == Agent::Agy {
            return match self.status {
                Status::Ready => tr("Ready", "就绪"),
                Status::SignedOut | Status::UnsupportedLogin => tr(
                    "Run agy login on the host, then press r.",
                    "请在主机上运行 agy login，再按 r 重新检测。",
                ),
                _ => tr(
                    "Check AGY on the host and press r.",
                    "请检查主机上的 AGY，再按 r 重新检测。",
                ),
            };
        }
        if agent == Agent::Claude {
            return match self.status {
                Status::Ready => tr("Ready", "就绪"),
                Status::Missing => tr(
                    "Claude Code not found. Install on the host and press r.",
                    "未找到 Claude Code。在主机安装后按 r 重新检测。",
                ),
                Status::SignedOut | Status::UnsupportedLogin => tr(
                    "Ask the service administrator to configure a Claude Code token or API key on the host, then press r.",
                    "请让管理员在主机上配置 Claude Code 令牌或 API 密钥，再按 r 重新检测。",
                ),
                _ => tr(
                    "Check Claude Code on the host and press r.",
                    "请检查主机上的 Claude Code，再按 r 重新检测。",
                ),
            };
        }
        if agent == Agent::Pi {
            return match self.status {
                Status::Ready => tr("Ready", "就绪"),
                Status::MissingModel => tr(
                    "Configure the default Pi model and login on the host. Press r to recheck.",
                    "请在主机上配置 Pi 默认模型并登录，再按 r 检测。",
                ),
                _ => tr(
                    "Check Node and Pi SDK on the host. Press r to recheck.",
                    "请检查主机上的 Node 和 Pi SDK，按 r 重试。",
                ),
            };
        }
        if agent == Agent::Rpi {
            return match self.status {
                Status::Ready => tr("Ready", "就绪"),
                Status::MissingModel => tr(
                    "Configure a model in RPi on the host, then press r to recheck.",
                    "请在执行主机上为 RPi 配置模型，再按 r 重新检测。",
                ),
                Status::Missing => tr(
                    "RPi not found. Install RPi on the host and recheck.",
                    "未找到 RPi。请在执行主机安装后重新检测。",
                ),
                Status::Unsupported => tr(
                    "Check the host's RPi launch settings.",
                    "请核对主机上的 RPi 启动配置。",
                ),
                _ => tr(
                    "Detection unavailable. Check RPi on the host and retry.",
                    "无法检测。请检查主机上的 RPi 后重试。",
                ),
            };
        }
        match self.status {
            Status::Ready if agent == Agent::Codex => tr("Ready", "就绪"),
            Status::Ready => tr("Signed in", "已登录"),
            Status::SignedOut => tr(
                "Configure Codex access on the host, then press r to recheck.",
                "请在执行主机上配置 Codex 访问方式，再按 r 重新检测。",
            ),
            Status::UnsupportedLogin => tr(
                "Unsupported login. Configure Codex access on the host, then press r to recheck.",
                "当前登录方式不受支持。请在执行主机上配置 Codex 访问方式，再按 r 重新检测。",
            ),
            Status::Missing => tr(
                "Codex not found. Install Codex on the host and recheck.",
                "未找到 Codex。请在执行主机安装后重新检测。",
            ),
            Status::Unsupported => tr(
                "Check Codex on the host. Use native credentials. Custom environment keys are unavailable. Press r.",
                "请核对主机上的 Codex 服务。请使用原生凭据，无法继承自定义环境密钥。按 r 复查。",
            ),
            Status::Unavailable | Status::MissingModel => tr(
                "Detection unavailable. Check Codex on the host and retry.",
                "无法检测。请检查主机上的 Codex 后重试。",
            ),
        }
    }
}

#[test]
fn agy_catalog_validates_the_entire_model_list() {
    use serde_json::json;
    let mut data = json!({"host":"test","root":"sample","workspaceId":"ws","git":true,"canManage":false,"status":"ready","profiles":[],
        "models":[{"id":"variant-low","inputs":["text"],"efforts":["default","low"],"defaultEffort":"low"},
            {"id":"custom/v2","inputs":["text"],"efforts":["default"],"defaultEffort":"default"}]});
    let decode =
        |v: &serde_json::Value| Catalog::decode(&serde_json::to_vec(v).unwrap(), "ws", Agent::Agy);
    assert!(decode(&data).is_ok());
    data["models"][1]["efforts"] = json!(["default", "invalid"]);
    assert!(decode(&data).is_err());
    data["models"][1] = data["models"][0].clone();
    assert!(decode(&data).is_err());
}

#[test]
fn grok_catalog_preserves_multiple_host_choices() {
    use serde_json::json;
    let mut data = json!({"host":"host","root":"test","workspaceId":"ws","git":true,"canManage":false,"status":"ready","profiles":[],
        "models":[{"id":"one","inputs":["text"],"efforts":["default"],"defaultEffort":"default"},
            {"id":"local/v2","inputs":["text"],"efforts":["default"],"defaultEffort":"default"}]});
    let decode =
        |v: &serde_json::Value| Catalog::decode(&serde_json::to_vec(v).unwrap(), "ws", Agent::Grok);
    assert!(decode(&data).is_ok());
    data["grokHost"] = json!({"projectTrusted":false,"instructions":0,"agents":3,"mcp":1,"plugins":0,"skills":0,"hooks":0});
    assert!(decode(&data).is_err());
    data["canManage"] = json!(true);
    assert!(decode(&data).is_ok());
    data["models"][1]["efforts"] = json!(["default", "high", "low"]);
    assert!(decode(&data).is_ok());
    data["models"][1]["efforts"] = json!(["default", "--debug"]);
    assert!(decode(&data).is_err());
    data["models"][1]["efforts"] = json!(["default"]);
    data["models"][1]["id"] = json!("one");
    assert!(decode(&data).is_err());
}
#[test]
fn rpi_catalog_checks_each_model_and_effort() {
    use serde_json::json;
    let catalog = json!({
        "host": "test", "root": "sample", "workspaceId": "ws", "git": true,
        "canManage": false, "status": "ready", "profiles": [],
        "models": [{"id":"local/demo-1", "inputs":["text"], "efforts":["off"], "defaultEffort":"off"}]
    });
    let decode = |value: &serde_json::Value| {
        Catalog::decode(&serde_json::to_vec(value).unwrap(), "ws", Agent::Rpi)
    };
    assert!(decode(&catalog).is_ok());
    for (field, value) in [
        ("id", json!("unqualified")),
        ("id", json!("a//c")),
        ("id", json!("a/-b")),
        ("id", json!("a/\u{202e}b")),
        ("inputs", json!(["text", "audio"])),
        ("efforts", json!(["off", "off"])),
        ("serviceRevision", json!(0)),
        ("defaultEffort", json!("high")),
    ] {
        let mut invalid = catalog.clone();
        invalid["models"][0][field] = value;
        assert!(decode(&invalid).is_err());
    }
}

#[derive(PartialEq)]
enum View {
    Session,
    Profiles,
    Edit,
    Name(String),
    Stale,
    Reselect,
}

pub(in crate::tui) struct Setup {
    service: String,
    pub(in crate::tui) project: Project,
    pub(in crate::tui) workspace: Workspace,
    pub(in crate::tui) agent: Agent,
    data: Catalog,
    choice: Option<Profile>,
    selected: Option<Profile>,
    view: View,
    pub(in crate::tui) choosing: bool,
    message: String,
    title: title::Title,
}

impl Setup {
    pub(in crate::tui) async fn open(
        wire: &Wire,
        token: &str,
        project: Project,
        workspace: Workspace,
        agent: Agent,
    ) -> Result<Self, Error> {
        if !workspace.execute {
            return Err(Error::Denied);
        }
        let mut query = if workspace.default {
            String::new()
        } else {
            format!("?workspaceId={}", workspace.id)
        };
        if agent != Agent::Codex {
            query.push(if workspace.default { '?' } else { '&' });
            query.push_str(if agent == Agent::Acp {
                "provider=acp"
            } else if agent == Agent::Grok {
                "provider=grok"
            } else if agent == Agent::Agy {
                "provider=agy"
            } else if agent == Agent::Pi {
                "provider=pi"
            } else if agent == Agent::Claude {
                "provider=claude"
            } else {
                "provider=rpi"
            });
        }
        if matches!(agent, Agent::Acp | Agent::Agy | Agent::Grok) {
            let mut frame = Frame::new()?;
            frame.title = if agent == Agent::Acp {
                tr("Checking ACP…", "正在检测 ACP…")
            } else if agent == Agent::Grok {
                tr("Checking Grok…", "正在检测 Grok…")
            } else {
                tr("Checking AGY…", "正在检测 AGY…")
            }
            .into();
            wrap(
                &mut frame.rows,
                &format!("{}   /   {}", wire.address, project.name),
                frame.width.max(2),
            );
            frame.keys = tr(
                " Checking host access · No task sent ",
                " 正在核对主机权限 · 未发送任务 ",
            )
            .into();
            frame.draw_setup()?;
        }
        let raw = wire
            .request(
                &format!("projects/{}/native{query}", project.id),
                None,
                Some(token),
                200,
            )
            .await?;
        let data = Catalog::decode(&raw, &workspace.id, agent)?;
        if !workspace.default && (!data.git || data.root != format!("yiwo-{}", workspace.id)) {
            return Err(Error::Conflict);
        }
        let choice = data.default_profile(agent);
        Ok(Self {
            service: wire.address.clone(),
            project,
            workspace,
            agent,
            data,
            selected: if agent != Agent::Codex {
                choice.clone()
            } else {
                None
            },
            choice,
            view: View::Session,
            choosing: false,
            message: String::new(),
            title: title::Title::default(),
        })
    }

    pub(super) async fn refresh_workspace(
        &self,
        wire: &Wire,
        token: &str,
    ) -> Result<Workspace, Error> {
        let mut current = wire
            .workspace(token, &self.project, &self.workspace.id)
            .await?;
        if current.branch != self.workspace.branch || !current.default && !current.execute {
            return Err(Error::Missing);
        }
        // Older services omit occupancy for the default directory. Preserve
        // the visible-session hint only when the service supplied no update.
        current.busy = current.busy.or(self.workspace.busy);
        Ok(current)
    }

    pub(in crate::tui) fn keep_title(&mut self, old: &mut Self) {
        self.title = std::mem::take(&mut old.title);
    }

    fn stale(&mut self, message: &str) {
        self.view = View::Stale;
        self.message = message.into();
        self.selected = None;
    }

    fn restore_agy(&mut self, previous: &Profile) {
        // Keep the requested identity through repeated checks, even if the
        // host temporarily reports an empty or unreadable role catalog.
        self.choice = Some(previous.clone());
        self.selected = self.choice.clone();
        if self.verified().is_none() {
            self.stale(if self.data.status == Status::Ready {
                tr(
                    "Role or model unavailable. Restore it and press r, or d to select defaults.",
                    "角色或模型不可用。恢复后按 r 复查，或按 d 改选默认项。",
                )
            } else {
                tr(
                    "Restore AGY access on the host and press r to recheck.",
                    "请在主机恢复 AGY 访问权限后按 r 复查。",
                )
            });
        }
    }

    fn available(&self, row: &Profile) -> bool {
        self.data.supports(row)
            && (self.agent != Agent::Agy
                || row.revision == 0
                || self
                    .data
                    .agy_agents
                    .iter()
                    .any(|a| a.revision as u64 == row.revision))
    }

    fn verified(&self) -> Option<&Profile> {
        self.selected.as_ref().filter(|row| {
            self.view == View::Session
                && !self.title.editing()
                && self.choice.as_ref() == Some(row)
                && self.available(row)
        })
    }

    async fn create(&mut self, wire: &Wire, token: &str) -> Result<Option<Action>, Error> {
        let row = self.verified().ok_or(Error::Conflict)?;
        let (profile, revision) = match (self.agent, row.slot) {
            (Agent::Acp, 0) => ("acp", row.revision),
            (Agent::Pi, 0) => ("pi", row.revision),
            (Agent::Grok, 0) => ("grok", 1),
            (Agent::Agy, 0) => ("agy", row.revision.max(1)),
            (Agent::Claude, 0) => ("claude", 1),
            (Agent::Rpi, 0) => ("rpi", row.revision.max(1)),
            (Agent::Codex, 0) => ("codex", row.service_revision.unwrap_or(1)),
            (Agent::Codex, 1) => ("codex-1", row.revision),
            (Agent::Codex, 2) => ("codex-2", row.revision),
            _ => return Err(Error::Protocol),
        };
        let id = command_id()?;
        let selected = crate::sessions::Selection {
            fork: None,
            model: &row.model,
            revision,
            effort: Some(&row.effort),
        };
        let title = self.title.for_creation(&self.project.name);
        if matches!(self.agent, Agent::Acp | Agent::Agy | Agent::Grok) {
            let mut frame = Frame::new()?;
            self.render(&mut frame);
            frame.title = if self.agent == Agent::Acp {
                tr("Creating private ACP session…", "正在创建 ACP 私有会话…")
            } else if self.agent == Agent::Grok {
                tr("Creating private Grok session…", "正在创建 Grok 私有会话…")
            } else {
                tr("Creating private AGY session…", "正在创建 AGY 私有会话…")
            }
            .into();
            frame.keys = tr(
                " Waiting for the host · No task sent ",
                " 正在等待主机 · 未发送任务 ",
            )
            .into();
            frame.draw_setup()?;
        }
        match wire
            .create(
                token,
                &self.data.workspace_id,
                profile,
                Some(selected),
                Some(&title),
                &id,
            )
            .await
        {
            Ok(result) => {
                let session = result["id"].as_str().ok_or(Error::Protocol)?;
                return Ok(Some(Action::Attach(session.into())));
            }
            Err(e @ (Error::Denied | Error::Status(404))) => return Err(e),
            Err(Error::Conflict) if self.agent == Agent::Acp => self.stale(tr(
                "Check ACP settings or archive a finished ACP session to free a slot. Recheck.",
                "请核对 ACP 配置，或归档已结束的 ACP 会话释放名额，再重新检测。",
            )),
            Err(Error::Conflict | Error::Status(400 | 422)) => self.stale(tr(
                "Profile or login changed. Recheck and choose again.",
                "配置或登录已改变。请重新检测并选择。",
            )),
            Err(error) => self.stale(&ui_format!(
                "Creation uncertain. Check Home → Sessions before retrying. {}  {id}",
                "创建结果未知。请先返回首页核对会话列表。{}  {id}",
                error.localized()
            )),
        }
        Ok(None)
    }

    async fn submit(&mut self, wire: &Wire, token: &str) -> Result<(), Error> {
        let Some(choice) = &self.choice else {
            return Ok(());
        };
        let save = self.view == View::Edit;
        if !self.data.supports(choice)
            || save && (!self.data.can_manage || choice.slot == 0)
            || !save && choice.slot != 0 && self.data.saved(choice.slot) != Some(choice)
        {
            return Ok(());
        }
        let mut request = serde_json::to_value(choice)?;
        request["workspaceId"] = self.data.workspace_id.clone().into();
        request["action"] = if save { "save" } else { "select" }.into();
        let id = command_id()?;
        let outcome = wire
            .put(
                &format!("projects/{}/native", self.project.id),
                request.to_string(),
                token,
                &id,
                None,
            )
            .await
            .and_then(|raw| Catalog::decode(&raw, &self.workspace.id, Agent::Codex));
        match outcome {
            Ok(data) => {
                let valid = data.host == self.data.host
                    && data.root == self.data.root
                    && data.supports(choice)
                    && (choice.slot == 0
                        || data.saved(choice.slot).is_some_and(|p| {
                            p.service_revision == choice.service_revision
                                && p.name == choice.name
                                && p.model == choice.model
                                && p.effort == choice.effort
                                && if save {
                                    p.revision > choice.revision
                                } else {
                                    p.revision == choice.revision
                                }
                        }));
                if !valid {
                    self.stale(tr(
                        "Target changed. Recheck and review the profile.",
                        "目标已改变。请重新检测并核对配置。",
                    ));
                } else if save {
                    self.choice = data.saved(choice.slot).cloned();
                    self.selected = None;
                    self.view = View::Profiles;
                    self.message = tr(
                        "Saved. Press Enter to select for a new session.",
                        "已保存。按 Enter 选用于新会话。",
                    )
                    .into();
                } else {
                    self.selected = Some(choice.clone());
                    self.view = View::Session;
                    self.message = tr(
                        "Selected · Nothing sent. Enter creates a private session only.",
                        "已选用 · 未发送消息。按 Enter 仅创建私有会话。",
                    )
                    .into();
                }
                self.data = data;
            }
            Err(e @ (Error::Denied | Error::Status(404))) => return Err(e),
            Err(Error::Conflict) => self.stale(tr(
                "Profile or login changed. Recheck and choose again.",
                "配置或登录已改变。请重新检测并选择。",
            )),
            Err(Error::Status(400 | 422)) => {
                self.message = tr(
                    "Check the profile name and settings.",
                    "请核对配置名称和参数。",
                )
                .into()
            }
            Err(error) => self.stale(&ui_format!(
                "Result unknown. Recheck before retrying. {}  {id}",
                "结果未知。请先重新检测。{}  {id}",
                error.localized()
            )),
        }
        Ok(())
    }

    fn cycle(&mut self, forward: bool) {
        let Some(mut default) = self.data.default_profile(self.agent) else {
            return;
        };
        let Some(current) = self.choice.as_ref() else {
            self.choice = if forward {
                Some(default)
            } else {
                self.data.profiles.last().cloned().or(Some(default))
            };
            self.view = View::Profiles;
            self.message.clear();
            return;
        };
        let mut rows = std::iter::once(&default).chain(&self.data.profiles);
        let count = 1 + self.data.profiles.len();
        let index = rows
            .position(|row| row.slot == current.slot)
            .unwrap_or_default();
        let next = if forward {
            (index + 1) % count
        } else {
            (index + count - 1) % count
        };
        if current.slot == 0 {
            default = current.clone();
        }
        self.choice = if next == 0 {
            Some(default)
        } else {
            self.data.profiles.get(next - 1).cloned()
        };
        self.view = View::Profiles;
        self.message.clear();
    }

    fn change(&mut self, model: bool, forward: bool) {
        let Some(row) = &mut self.choice else {
            return;
        };
        if row.slot != 0 && self.view != View::Edit {
            return;
        }
        let next = |index: Option<usize>, count: usize| {
            index.map_or(0, |i| {
                if forward {
                    (i + 1) % count
                } else {
                    (i + count - 1) % count
                }
            })
        };
        let index = self.data.models.iter().position(|m| m.id == row.model);
        if model {
            let m = &self.data.models[next(index, self.data.models.len())];
            row.model = m.id.clone();
            if self.agent == Agent::Codex {
                row.service_revision = m.service_revision;
            } else if let Some(revision) = m.service_revision {
                row.revision = revision;
            }
            row.effort = m.default_effort.clone();
        } else if let Some(i) = index {
            let efforts = &self.data.models[i].efforts;
            row.effort =
                efforts[next(efforts.iter().position(|e| *e == row.effort), efforts.len())].clone();
        }
        self.message.clear();
    }

    fn start_edit(&mut self, slot: u8) {
        if !self.data.can_manage || self.data.status != Status::Ready {
            return;
        }
        let Some(mut row) = self
            .data
            .saved(slot)
            .cloned()
            .or_else(|| self.data.default_profile(self.agent))
        else {
            return;
        };
        if row.slot == 0 {
            if let Some(current) = &self.choice
                && self.data.supports(current)
            {
                row.service_revision = current.service_revision;
                row.model = current.model.clone();
                row.effort = current.effort.clone();
            }
            row.slot = slot;
            row.name = format!("Codex {slot}");
            self.view = View::Name(String::new());
        } else {
            self.view = View::Edit;
        }
        self.choice = Some(row);
        self.message.clear();
    }

    fn can_name_session(&self) -> bool {
        !self.choosing
            && matches!(self.view, View::Session | View::Profiles)
            && self.data.status == Status::Ready
            && self.choice.is_some()
    }

    pub(super) async fn input(
        &mut self,
        wire: &Wire,
        token: &str,
        event: &Event,
        ready: bool,
    ) -> Result<Option<Action>, Error> {
        if self.title.editing() {
            self.title.input(event);
            return Ok(None);
        }
        if let View::Name(name) = &mut self.view {
            if edit(name, event, 512) {
                return Ok(None);
            }
            match key(event) {
                Some(Key::Enter) if projects::valid_name(name) => {
                    if let Some(row) = &mut self.choice {
                        row.name = std::mem::take(name);
                    }
                    self.view = View::Edit;
                }
                Some(Key::Esc) => self.view = View::Edit,
                _ => (),
            }
            return Ok(None);
        }
        let Some(pressed) = key(event) else {
            return Ok(None);
        };
        let editing = self.view == View::Edit;
        match pressed {
            Key::Char('q') => return Ok(Some(Action::Quit)),
            Key::Char('n') if self.can_name_session() => self.title.start(),
            Key::Esc if self.choosing && !editing => return Ok(Some(Action::Projects)),
            Key::Esc if matches!(self.view, View::Profiles | View::Edit) => {
                self.choice = self
                    .selected
                    .clone()
                    .or_else(|| self.data.default_profile(self.agent));
                self.view = View::Session;
                self.message.clear();
            }
            Key::Esc => return Ok(Some(Action::Projects)),
            Key::Char('p' | 'i' | 'l' | 'y' | 'b' | 'x' | 'r') | Key::Enter
                if !editing
                    && (pressed != Key::Enter
                        || self.view == View::Stale
                        || self.data.status != Status::Ready) =>
            {
                let agent = match (pressed, self.agent) {
                    (Key::Char('x'), _) => Agent::Acp,
                    (Key::Char('i'), _) => Agent::Pi,
                    (Key::Char('b'), _) => Agent::Grok,
                    (Key::Char('y'), _) => Agent::Agy,
                    (Key::Char('l'), _) => Agent::Claude,
                    (Key::Char('p'), Agent::Codex) => Agent::Rpi,
                    (Key::Char('p'), Agent::Claude | Agent::Agy | Agent::Grok | Agent::Acp) => {
                        Agent::Codex
                    }
                    (Key::Char('p'), Agent::Rpi | Agent::Pi) => Agent::Codex,
                    _ => self.agent,
                };
                let mut fresh = Self::open(
                    wire,
                    token,
                    self.project.clone(),
                    self.refresh_workspace(wire, token).await?,
                    agent,
                )
                .await?;
                if fresh.data.host != self.data.host || fresh.data.root != self.data.root {
                    return Err(Error::Conflict);
                }
                fresh.title = std::mem::take(&mut self.title);
                fresh.choosing = self.choosing;
                if agent == Agent::Agy
                    && agent == self.agent
                    && let Some(previous) = &self.choice
                {
                    fresh.restore_agy(previous);
                }
                if matches!(agent, Agent::Pi | Agent::Rpi)
                    && agent == self.agent
                    && let Some(previous) = &self.choice
                {
                    fresh.choice = Some(previous.clone());
                    fresh.selected = fresh.choice.clone();
                    if !fresh.data.supports(previous) && fresh.data.status == Status::Ready {
                        fresh.view = View::Reselect;
                        fresh.message = tr(
                            "Previous model or level unavailable. Press m to choose again.",
                            "原模型或思考等级不可用。按 m 重新选择。",
                        )
                        .into();
                    }
                }
                if agent != self.agent || agent != Agent::Codex {
                    *self = fresh;
                    return Ok(None);
                }
                fresh.view = View::Profiles;
                let changed = self.choice.as_ref().is_some_and(|previous| {
                    !fresh.data.supports(previous)
                        || previous.slot != 0 && fresh.data.saved(previous.slot) != Some(previous)
                });
                if changed || matches!(self.view, View::Stale | View::Reselect) {
                    // A recheck must not confirm a substituted default.
                    fresh.choice = None;
                    fresh.view = View::Reselect;
                    fresh.message = tr(
                        "Previous choice unavailable or changed. Choose again.",
                        "原配置不可用或已更改。请重新选择。",
                    )
                    .into();
                } else if self.choice.is_some() {
                    fresh.choice.clone_from(&self.choice);
                }
                *self = fresh;
            }
            Key::Char('c' | 't' | 'f' | 'h') if self.choosing => (),
            Key::Enter if self.choosing && ready && !editing => {
                if self.agent == Agent::Codex {
                    self.submit(wire, token).await?;
                }
                if self.verified().is_some() {
                    self.choosing = false;
                    self.view = View::Session;
                    self.message = tr(
                        "Selected · No session created. Review before creating.",
                        "已选用 · 尚未创建会话，请核对。",
                    )
                    .into();
                }
            }
            Key::Char('f') if !editing && self.workspace.default => {
                return Ok(Some(Action::Profiles(self.project.clone())));
            }
            Key::Char('h') if !editing && self.workspace.default => {
                return Ok(Some(Action::Histories(self.project.clone())));
            }
            Key::Char('d')
                if self.agent == Agent::Agy
                    && self.view == View::Stale
                    && self.data.status == Status::Ready
                    && self.choice.as_ref().is_some_and(|row| !self.available(row)) =>
            {
                self.choice = self.data.default_profile(self.agent);
                self.selected = self.choice.clone();
                self.view = View::Session;
                self.message = tr(
                    "Default AGY role and model selected. Review before creating.",
                    "已选择默认 AGY 角色和模型，请核对后再创建。",
                )
                .into();
            }
            _ if self.view == View::Stale => (),
            Key::Char('t') if !editing && self.view != View::Reselect => {
                return Ok(Some(Action::Worktrees));
            }
            Key::Left | Key::Right | Key::Char('m')
                if matches!(
                    self.agent,
                    Agent::Pi | Agent::Rpi | Agent::Agy | Agent::Grok
                ) && self.data.status == Status::Ready
                    && (self.view == View::Reselect || (ready && self.verified().is_some())) =>
            {
                self.change(true, pressed != Key::Left);
                self.selected = self.choice.clone();
                self.view = View::Session;
            }
            Key::Char('a')
                if self.agent == Agent::Agy
                    && ready
                    && self.verified().is_some()
                    && !self.data.agy_agents.is_empty() =>
            {
                if let Some(row) = &mut self.choice {
                    let roles = &self.data.agy_agents;
                    let next = roles
                        .iter()
                        .position(|r| r.revision as u64 == row.revision)
                        .map_or(0, |i| i + 1);
                    row.revision = roles.get(next).map_or(0, |r| r.revision as u64);
                    self.selected = self.choice.clone();
                }
            }
            Key::Enter if self.agent != Agent::Codex && ready => {
                return self.create(wire, token).await;
            }
            Key::Char('[' | ']')
                if matches!(
                    self.agent,
                    Agent::Claude | Agent::Pi | Agent::Rpi | Agent::Agy | Agent::Grok
                ) && ready
                    && self.verified().is_some() =>
            {
                self.change(false, pressed == Key::Char(']'));
                self.selected = self.choice.clone();
            }
            // Fixed profiles cannot enter the Codex editor.
            // No profile mutation, selection PUT or parameter overrides apply.
            _ if self.agent != Agent::Codex => (),
            Key::Up | Key::Char('k') if !editing => self.cycle(false),
            Key::Down | Key::Char('j') if !editing => self.cycle(true),
            _ if self.view == View::Reselect => (),
            Key::Tab if !editing => {
                self.view = if self.view == View::Session {
                    View::Profiles
                } else {
                    View::Session
                }
            }
            _ if self.data.status != Status::Ready => (),
            Key::Char('1' | '2') if !editing => {
                self.start_edit(if pressed == Key::Char('1') { 1 } else { 2 })
            }
            Key::Char('e') if editing => self.view = View::Name(String::new()),
            Key::Left | Key::Right | Key::Char('m') => self.change(true, pressed != Key::Left),
            Key::Char('[' | ']') => self.change(false, pressed == Key::Char(']')),
            Key::Char('c') if ready && !editing => {
                // Use only the result of this selection check. A rejected check
                // must never fall through to an earlier verified profile.
                self.selected = None;
                self.submit(wire, token).await?;
                if self.verified().is_some() {
                    return self.create(wire, token).await;
                }
            }
            Key::Enter if ready && self.verified().is_some() => {
                return self.create(wire, token).await;
            }
            Key::Enter if ready && !editing => self.submit(wire, token).await?,
            Key::Char('s') if ready && editing => self.submit(wire, token).await?,
            _ => (),
        }
        Ok(None)
    }

    pub(in crate::tui) fn render(&self, frame: &mut Frame) -> bool {
        let data = &self.data;
        let width = frame.width.max(2);
        let title = match self.view {
            View::Session if self.choosing => tr("Agent and model", "Agent 与模型"),
            View::Session => tr("New session   [Private]", "新建会话   [私有]"),
            View::Edit | View::Name(_) => tr("Edit project profile", "编辑项目配置"),
            _ => tr("Agent and model", "Agent 与模型"),
        };
        frame.title = ui_format!("{title}   /   Online", "{title}   /   在线");
        wrap(
            &mut frame.rows,
            &format!("{}   /   {}", self.service, self.project.name),
            width,
        );
        let kind = if data.git {
            "Git"
        } else {
            tr("Plain directory", "普通目录")
        };
        wrap(
            &mut frame.rows,
            &ui_format!("  Host        {}", "  执行主机    {}", data.host),
            width,
        );
        let location = match self.workspace.branch.as_deref() {
            Some(branch) => format!("{branch}   /   {}", data.root),
            None => ui_format!(
                "project root / {}   ({kind})",
                "项目根目录 / {}   ({kind})",
                data.root
            ),
        };
        wrap(
            &mut frame.rows,
            &ui_format!("  Workspace   {location}", "  工作树      {location}"),
            width,
        );
        if self.workspace.writable_overlap || self.workspace.busy == Some(true) {
            wrap(
                &mut frame.rows,
                tr(
                    "! Shared directory · Concurrent writes may conflict.",
                    "! 共用目录，同时写入可能冲突。",
                ),
                width,
            );
        }
        if self.can_name_session() {
            self.title.render(frame);
            if self.title.editing() {
                return false;
            }
        } else {
            frame.rows.push(String::new());
        }
        let version = data.version.as_deref().unwrap_or_default();
        let status = if self.view == View::Stale && data.status == Status::Ready {
            tr("Recheck required", "需要重新检测")
        } else {
            data.description(self.agent)
        };
        let name = self.agent.name();
        wrap(
            &mut frame.rows,
            &format!("{name}  {version}   {status}"),
            width,
        );
        let switch = match self.agent {
            Agent::Codex => "p RPi   i Pi   l Claude Code   y AGY   x ACP   b Grok",
            Agent::Claude | Agent::Agy | Agent::Grok | Agent::Acp => "p Codex",
            Agent::Rpi | Agent::Pi => "p Codex",
        };
        if !self.message.is_empty() {
            wrap(&mut frame.rows, &self.message, width);
        }
        if self.view != View::Stale
            && let Some(summary) = &data.grok_host
        {
            let trust = if summary.project_trusted {
                tr("Trusted", "已信任")
            } else {
                tr("Untrusted", "未信任")
            };
            wrap(
                &mut frame.rows,
                &ui_format!(
                    "  Grok config · {trust} · Instructions {} · Agents {}",
                    "  Grok 配置 · {trust} · 指令 {} · Agent {}",
                    summary.instructions,
                    summary.agents
                ),
                width,
            );
            wrap(
                &mut frame.rows,
                &ui_format!(
                    "  Plugins {} · MCP {} · Skills {} · Hooks {}",
                    "  插件 {} · MCP {} · 技能 {} · 钩子 {}",
                    summary.plugins,
                    summary.mcp,
                    summary.skills,
                    summary.hooks
                ),
                width,
            );
            wrap(
                &mut frame.rows,
                tr(
                    "  Run grok inspect in this folder on the host. Press r to recheck.",
                    "  在主机该目录运行 grok inspect。按 r 重新检查。",
                ),
                width,
            );
        }
        if self.view == View::Stale || data.status != Status::Ready {
            frame.rows.push(String::new());
            frame.rows.push(ui_format!(
                "> [r] Recheck {name} on this host",
                "> [r] 重新检测主机上的 {name}"
            ));
            frame.rows.push(
                tr(
                    "  Native credentials stay on the host. Never paste them here.",
                    "  原生凭据由主机管理。请勿在此粘贴。",
                )
                .into(),
            );
            wrap(&mut frame.rows, &format!("  {switch}"), width);
            frame.keys = if self.choosing || self.view == View::Stale {
                tr(" r recheck   Esc back ", " r 重新检测   Esc 返回 ")
            } else if self.workspace.default {
                tr(
                    " t workspace   r recheck   f fixtures   h histories   Esc projects ",
                    " t 工作树   r 重新检测   f 测试环境   h 历史   Esc 项目 ",
                )
            } else {
                tr(
                    " r recheck   t workspace   Esc back ",
                    " r 重新检测   t 工作树   Esc 返回 ",
                )
            }
            .into();
            return false;
        }
        if self.agent != Agent::Codex {
            let Some(row) = self.verified() else {
                return false;
            };
            frame.rows.push(String::new());
            frame.rows.push(ui_format!(
                "> {name}   /   Host model",
                "> {name}   /   主机模型"
            ));
            wrap(
                &mut frame.rows,
                &ui_format!("  Model      {}", "  模型       {}", row.model),
                width,
            );
            wrap(
                &mut frame.rows,
                &ui_format!("  Thinking   {}", "  思考等级   {}", row.effort),
                width,
            );
            if self.agent == Agent::Agy && data.agy_role_check_failed {
                wrap(
                    &mut frame.rows,
                    tr(
                        "  Can't verify AGY roles. Check agy agent on the host, then r.",
                        "  无法核实角色。请在主机检查 agy agent 后按 r。",
                    ),
                    width,
                );
            }
            if self.agent == Agent::Agy && !data.agy_agents.is_empty() {
                let role = data
                    .agy_agents
                    .iter()
                    .find(|r| r.revision as u64 == row.revision)
                    .map_or(tr("Default agent", "默认角色"), |a| a.name.as_str());
                wrap(
                    &mut frame.rows,
                    &ui_format!(
                        "  Agent      {}   a change",
                        "  角色       {}   a 切换",
                        role
                    ),
                    width,
                );
            }
            if matches!(self.agent, Agent::Pi | Agent::Rpi | Agent::Agy)
                || (self.agent == Agent::Grok
                    && (data.models.len() > 1 || data.models.iter().any(|m| m.efforts.len() > 1)))
            {
                frame.rows.push(
                    tr(
                        "  m or ← → model   [ or ] thinking level",
                        "  m 或 ← → 切换模型   [ 或 ] 切换思考等级",
                    )
                    .into(),
                );
            } else if self.agent == Agent::Claude && data.models.iter().any(|m| m.efforts.len() > 1)
            {
                frame.rows.push(
                    tr(
                        "  [ or ] change session effort",
                        "  [ 或 ] 切换会话推理强度",
                    )
                    .into(),
                );
            }
            frame.rows.push(
                if self.agent == Agent::Claude {
                    tr(
                        "  Review file operations · Answer questions · /status for shell",
                        "  审批文件操作 · 回答问题 · 用 /status 查看命令执行能力",
                    )
                } else if self.agent == Agent::Acp {
                    tr(
                        "  Text only · Permission requests denied · Host profile checked at creation",
                        "  仅文本 · 自动拒绝权限请求 · 创建时核对主机配置",
                    )
                } else if self.agent == Agent::Rpi {
                    if data.workspace_tools {
                        tr("  Review host tools · Commands and MCP may access other files and the network", "  审批主机工具 · 命令和 MCP 可访问其他文件和网络")
                    } else {
                        tr("  Chat only · Check RPi permission hook on Linux. r recheck", "  仅对话 · 请检查 Linux 主机的 RPi 审批扩展，按 r 重新检测")
                    }
                } else if self.agent == Agent::Pi && !data.workspace_tools {
                    tr(
                        "  Chat only · Check Linux userns, bwrap, Python 3, Bash and Node. r recheck",
                        "  仅对话 · 检查 Linux 用户命名空间、bwrap、Python 3、Bash 和 Node。r 重新检测",
                    )
                } else if self.agent == Agent::Pi {
                    if data.models.iter().any(|m| m.id == row.model && m.inputs.iter().any(|i|i=="image")) {
                        tr("  Text and PNG · Review workspace tool requests","  支持文本和 PNG · 工作区工具需要审批")
                    } else {
                        tr("  Text input · Review workspace tool requests","  文本输入 · 工作区工具需要审批")
                    }
                } else if matches!(self.agent, Agent::Agy | Agent::Grok) {
                    tr("  Host may allow edits, commands, other files and network · /status","  主机可能允许编辑、运行命令、访问其他文件或网络 · /status")
                } else {
                    tr("  Text only · No tools", "  仅文本 · 无工具")
                }
                .into(),
            );
            frame.rows.push(String::new());
            if self.choosing {
                frame.rows.push(
                    tr(
                        "  For new sessions only. The current binding stays unchanged.",
                        "  只用于新会话，当前会话绑定保持不变。",
                    )
                    .into(),
                );
                frame.rows.push(
                    tr(
                        "  p Codex   i Pi   l Claude Code   y AGY   x ACP   b Grok",
                        "  p Codex   i Pi   l Claude Code   y AGY   x ACP   b Grok",
                    )
                    .into(),
                );
                let fits = frame.rows.len() <= frame.height && frame.width >= 48;
                frame.keys = if fits {
                    tr(
                        " Enter use profile   r recheck   Esc back ",
                        " Enter 选用配置   r 重新检测   Esc 返回 ",
                    )
                } else {
                    tr(" Enlarge terminal   Esc back ", " 请放大终端   Esc 返回 ")
                }
                .into();
                return fits;
            }
            frame.rows.push(ui_format!(
                "  Create starts a private {name} session without sending a task.",
                "  创建私有 {name} 会话，不会发送任务。",
            ));
            if self.agent == Agent::Pi {
                wrap(
                    &mut frame.rows,
                    tr(
                        "  Pi SDK · Steer or follow up during a turn.",
                        "  Pi SDK · 运行时可以引导或追加消息。",
                    ),
                    width,
                );
            }
            if matches!(
                self.agent,
                Agent::Claude | Agent::Agy | Agent::Grok | Agent::Acp
            ) {
                wrap(
                    &mut frame.rows,
                    if self.agent == Agent::Grok {
                        tr(
                            "  Operations needing approval stop. If login or history changes, start a new session.",
                            "  需要审批时操作会停止。登录或历史发生变化后请新建会话。",
                        )
                    } else if self.agent == Agent::Agy {
                        tr(
                            "  Approval requests are denied. Resume with the same host account.",
                            "  需要审批的操作会被拒绝。请用同一主机账号接续会话。",
                        )
                    } else if self.agent == Agent::Acp {
                        tr(
                            "  Without history loading, start a new session after disconnecting.",
                            "  对端不支持加载历史时，断开后请新建会话。",
                        )
                    } else {
                        tr(
                            "  After a service restart, create a new session.",
                            "  服务重启后请新建会话。",
                        )
                    },
                    width,
                );
            }
            let fits = frame.rows.len() <= frame.height && frame.width >= 48;
            frame.keys = if fits {
                tr(
                    " Enter create private session   p Codex   r recheck   t workspace   Esc back ",
                    " Enter 创建私有会话   p Codex   r 重新检测   t 工作树   Esc 返回 ",
                )
            } else {
                tr(" Enlarge terminal   Esc back ", " 请放大终端   Esc 返回 ")
            }
            .into();
            return fits;
        }
        if let View::Name(text) = &self.view {
            wrap(
                &mut frame.rows,
                &ui_format!("> Profile name   {text}_", "> 配置名称   {text}_"),
                width,
            );
            frame.keys = tr(
                " Enter apply name   Esc keep name ",
                " Enter 应用名称   Esc 保留名称 ",
            )
            .into();
            return false;
        }
        let editing = self.view == View::Edit;
        if !editing {
            for slot in 0..=2 {
                let name = if slot == 0 {
                    tr("Codex   /   Host models", "Codex   /   主机模型")
                } else if let Some(saved) = data.saved(slot) {
                    &saved.name
                } else {
                    continue;
                };
                let current = self.choice.as_ref().filter(|row| row.slot == slot);
                let mark = if current.is_some() { ">" } else { " " };
                let model = if let Some(row) = current {
                    row.model.as_str()
                } else if let Some(profile) = data.saved(slot) {
                    profile.model.as_str()
                } else {
                    data.models.first().map_or("", |model| model.id.as_str())
                };
                frame.rows.push(format!("{mark} {slot}   {name}   {model}"));
            }
        }
        let Some(row) = &self.choice else {
            frame.keys = if self.choosing {
                ui_format!(
                    " j/k choose again   r recheck   Esc back   {switch} ",
                    " j/k 重新选择   r 重新检测   Esc 返回   {switch} "
                )
            } else {
                ui_format!(
                    " j/k choose again   {switch}   r recheck   Esc projects ",
                    " j/k 重新选择   {switch}   r 重新检测   Esc 项目 "
                )
            };
            return false;
        };
        frame.rows.push(String::new());
        wrap(
            &mut frame.rows,
            &ui_format!(
                "Profile   {}   /   {}",
                "配置      {}   /   {}",
                row.slot,
                row.name
            ),
            width,
        );
        wrap(
            &mut frame.rows,
            &ui_format!("Model     {}", "模型      {}", row.model),
            width,
        );
        wrap(
            &mut frame.rows,
            &ui_format!("Effort    {}", "推理强度  {}", row.effort),
            width,
        );
        if let Some(model) = data.models.iter().find(|m| m.id == row.model) {
            frame.rows.push(ui_format!(
                "Inputs    {}",
                "输入      {}",
                model.inputs.join(", ")
            ));
        }
        if !data.supports(row) {
            frame.rows.push(
                tr(
                    "! Unavailable. Select another model or profile.",
                    "! 不可用。请选择其他模型或配置。",
                )
                .into(),
            );
        }
        if editing || row.slot == 0 {
            frame.rows.push(
                tr(
                    "  ← / → change model    [ or ] change reasoning effort",
                    "  ← / → 切换模型    [ 或 ] 切换推理强度",
                )
                .into(),
            );
        }
        if editing {
            frame.rows.push(
                tr(
                    "  Save for project members. Existing sessions stay unchanged.",
                    "  保存给获准项目成员。已有会话保持不变。",
                )
                .into(),
            );
        } else {
            if data.can_manage {
                frame.rows.push(
                    tr(
                        "  1 / 2 add or edit project profile",
                        "  1 / 2 添加或编辑项目配置",
                    )
                    .into(),
                );
            }
            wrap(&mut frame.rows, &format!("  {switch}"), width);
            if !self.choosing {
                frame.rows.push(
                    if self.workspace.default {
                        tr(
                            "  t workspace   f fixtures   h histories",
                            "  t 工作树   f 测试环境   h 历史",
                        )
                    } else {
                        tr("  t workspace", "  t 工作树")
                    }
                    .into(),
                );
            }
            if self.choosing && self.message.is_empty() {
                frame.rows.push(
                    tr(
                        "  For new sessions only. The current binding stays unchanged.",
                        "  只用于新会话，当前会话绑定保持不变。",
                    )
                    .into(),
                );
            } else if self.message.is_empty() {
                frame.rows.push(
                    tr(
                        "  Create starts a private Codex thread without sending a task.",
                        "  创建私有 Codex 会话，不会发送任务。",
                    )
                    .into(),
                );
            }
        }
        let fits = frame.rows.len() <= frame.height && frame.width >= 48;
        frame.keys = if !fits {
            tr(" Enlarge terminal   Esc back ", " 请放大终端   Esc 返回 ")
        } else if editing {
            tr(
                " e name   s save profile   Esc cancel ",
                " e 名称   s 保存配置   Esc 取消 ",
            )
        } else if self.choosing {
            tr(
                " Enter use profile   j/k select   r recheck   Esc back ",
                " Enter 选用配置   j/k 选择   r 重新检测   Esc 返回 ",
            )
        } else if self.verified().is_some() {
            tr(
                " Enter create private session   Tab profiles   r recheck   Esc back ",
                " Enter 创建私有会话   Tab 配置   r 重新检测   Esc 返回 ",
            )
        } else {
            tr(
                " c create private session  Enter select  j/k  Tab profiles  r recheck  Esc",
                " c 创建私有会话  Enter 选用  j/k 选择  Tab 配置  r 重新检测  Esc 返回 ",
            )
        }
        .into();
        fits && data.supports(row)
    }
}

/// Reuse native discovery without applying defaults or changing the session target.
pub(in crate::tui) async fn capabilities(
    room: &crate::inputs::Room<'_>,
    workspace: &str,
    prompts: &mut super::Prompts,
) -> Result<Vec<Model>, Error> {
    let session = room
        .wire
        .session_summary(room.token, room.state.session_id.as_str())
        .await?;
    if session.workspace_id != workspace || !session.editable() {
        return Err(Error::Conflict);
    }
    let project = projects::for_session(room.wire, room.token, prompts, &session).await?;
    let ws = room.wire.workspace(room.token, &project, workspace).await?;
    let b = &room.state.binding;
    let agent = Agent::for_profile(b.profile_id.as_str()).ok_or(Error::Status(422))?;
    let setup = Setup::open(room.wire, room.token, project, ws, agent).await?;
    if b.host.as_ref().map(|s| s.as_str()) != Some(setup.data.host.as_str())
        || b.root.as_ref().map(|s| s.as_str()) != Some(setup.data.root.as_str())
        || setup.data.status != Status::Ready
    {
        return Err(Error::Status(422));
    }
    let mut models = setup.data.models;
    if matches!(agent, Agent::Pi | Agent::Rpi) || b.profile_id.as_str() == "codex" {
        models.retain(|m| m.service_revision.unwrap_or(1) == b.profile_revision);
    }
    let current = b.model.as_ref().ok_or(Error::Status(422))?.as_str();
    if matches!(agent, Agent::Codex) && !models.is_empty() {
        let effort = b.effort.as_ref().ok_or(Error::Status(422))?.as_str();
        if let Some(selected) = models.iter_mut().find(|m| m.id == current) {
            if !selected.efforts.iter().any(|e| e == effort) {
                selected.efforts.push(effort.into());
            }
        } else {
            models.insert(
                0,
                Model {
                    service_revision: models[0].service_revision,
                    id: current.into(),
                    efforts: vec![effort.into()],
                    default_effort: effort.into(),
                    inputs: vec!["text".into()],
                },
            );
        }
    }
    let index = models
        .iter()
        .position(|m| m.id == current)
        .ok_or(Error::Status(422))?;
    models.swap(0, index);
    let model = &models[0];
    if models[1..].iter().any(|m| m.id == current)
        || b.effort
            .as_ref()
            .is_none_or(|s| !model.efforts.iter().any(|v| v == s.as_str()))
    {
        return Err(Error::Status(422));
    }
    Ok(models)
}

/// Only offer a detected text receiver for this session's current workspace.
pub(in crate::tui) async fn transfer_target(
    room: &crate::inputs::Room<'_>,
    prompts: &mut super::Prompts,
) -> Result<(String, String, String, u64), Error> {
    let b = &room.state.binding;
    let (agent, profile) = match b.profile_id.as_str() {
        "rpi" => (Agent::Claude, "claude"),
        "claude" => (Agent::Rpi, "rpi"),
        _ => return Err(Error::Conflict),
    };
    let session = room
        .wire
        .session_summary(room.token, room.state.session_id.as_str())
        .await?;
    if !session.editable() || session.profile_id.as_deref() != Some(b.profile_id.as_str()) {
        return Err(Error::Conflict);
    }
    let project = projects::for_session(room.wire, room.token, prompts, &session).await?;
    let ws = room
        .wire
        .workspace(room.token, &project, &session.workspace_id)
        .await?;
    let setup = Setup::open(room.wire, room.token, project, ws, agent).await?;
    if b.host.as_ref().map(|v| v.as_str()) != Some(setup.data.host.as_str())
        || b.root.as_ref().map(|v| v.as_str()) != Some(setup.data.root.as_str())
    {
        return Err(Error::Conflict);
    }
    let target = setup
        .data
        .default_profile(agent)
        .ok_or(Error::Status(422))?;
    Ok((
        profile.into(),
        target.model,
        target.effort,
        target.revision.max(1),
    ))
}
