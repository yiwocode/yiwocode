import { available, type Profile, type Native } from "./native";
import { Fragment, useEffect, useState, type ReactNode } from "react";
import { useStudio, navButton } from "./Studio";
import { Tool, useLook, useText, Popup, toast } from "./UI";
import { ThinkingChoices, level, profileOf } from "./Models";
import { Icon, more, providers, Glyph, down, spacer } from "./Symbols";
import { agentNames, discover, type Target, type Provider } from "./native";
import { reason } from "./Capabilities";
import { useLoad } from "./Inspector";
import { request, text, destination } from "./api";
import * as admin from "./administration";
import * as policy from "./settings";

function Pref({
  name,
  help,
  children,
}: {
  name: ReactNode;
  help?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className="pref">
      <div className="grow">
        <b>{name}</b>
        {help && <p>{help}</p>}
      </div>
      <div className="cluster">{children}</div>
    </div>
  );
}
function Switch({
  name,
  help,
  on,
  change,
}: {
  name: string;
  help: string;
  on: boolean;
  change: (v: boolean) => void;
}) {
  return (
    <Pref name={name} help={help}>
      <button
        className={"switch " + (on ? "on" : "")}
        role="switch"
        aria-label={name}
        aria-checked={on}
        onClick={() => change(!on)}
      />
    </Pref>
  );
}
export function Settings() {
  const d = useStudio(),
    { t, configure, settings, catalog, user } = d;
  const look = useLook(),
    v = look.value;
  function save(changes: Partial<typeof v>) {
    const next = { ...v, ...changes };
    if (!look.save(next)) {
      look.choose(next);
      toast(t("Saved for this tab only.", "仅保存在当前标签页。"));
    }
  }
  const mod = /Mac|iPhone|iPad/.test(navigator.platform) ? "⌘" : "Ctrl";
  const categories = [
    [
      "general",
      "settings",
      t("General", "通用"),
      t("Set typing and workspace defaults.", "调整输入习惯和工作台默认行为。"),
    ],
    [
      "appearance",
      "sun",
      t("Appearance", "外观"),
      t(
        "Choose how you read on this device.",
        "为这台设备选择合适的阅读环境。",
      ),
    ],
    [
      "agents",
      "terminal",
      t("Agents and models", "Agent 与模型"),
      t(
        "New sessions use the last model you selected.",
        "新会话会沿用最近使用的模型，也可以在这里更改默认值。",
      ),
    ],
    [
      "projects",
      "folder",
      t("Projects and directories", "项目与目录"),
      t(
        "Manage the current server’s projects in the sidebar.",
        "管理当前服务器上显示在侧栏的项目。",
      ),
    ],
    [
      "servers",
      "monitor",
      t("Servers", "服务器"),
      t(
        "Switch hosts or add a YiwoCode server.",
        "切换工作主机，或添加另一台电脑上的 YiwoCode 服务。",
      ),
    ],
    [
      "policy",
      "shield",
      t("Run policy", "运行策略"),
      t(
        "Review concurrency, idle agents and approvals before saving.",
        "集中管理并发、空闲回收和审批行为。修改后可先核对影响。",
      ),
    ],
    [
      "members",
      "user",
      t("Members and audit", "成员与审计"),
      t(
        "Manage project access separately from session sharing.",
        "分别管理项目访问与会话分享。",
      ),
    ],
    [
      "alerts",
      "bell",
      t("Notifications", "通知"),
      t("Choose what needs your attention.", "决定哪些进展需要你留意。"),
    ],
    [
      "shortcuts",
      "keyboard",
      t("Shortcuts", "快捷键"),
      t(
        "Move between sessions and send messages using the keyboard.",
        "在工作台中使用键盘切换窗口、定位会话和发送消息。",
      ),
    ],
    [
      "account",
      "user",
      t("Account and devices", "账号与设备"),
      t(
        "Review your identity, devices and project members.",
        "查看当前登录身份、设备和项目成员。",
      ),
    ],
  ] as const;
  const [key, , name, desc] =
    categories.find((c) => c[0] === settings) ?? categories[0];
  useEffect(() => {
    const strip = document.querySelector("#settings .sections");
    if (strip) strip.scrollLeft = 0;
    const reveal = () => {
      strip
        ?.querySelector(".active")
        ?.scrollIntoView({ block: "nearest", inline: "nearest" });
    };
    reveal();
    window.addEventListener("resize", reveal);
    return () => window.removeEventListener("resize", reveal);
  }, [key]);
  function add() {
    d.menu("add");
  }
  return (
    <section id="settings">
      <nav>
        <button className="strong" onClick={() => configure("")}>
          <Icon name="back" />
          {t("Back to workspace", "返回工作台")}
        </button>
        <div className="section">{t("Settings", "设置")}</div>
        <div className="sections">
          {categories.map(([id, icon, title]) => (
            <div key={id} style={{ display: "contents" }}>
              {navButton(icon, title, () => configure(id), null, key === id)}
            </div>
          ))}
        </div>
      </nav>
      <main className="grow scroll" key={key}>
        <div className="settingsBody">
          <h1>{name}</h1>
          <p>{desc}</p>
          {key === "general" && (
            <>
              <h3>{t("Conversation", "对话")}</h3>
              <Switch
                name={t("Enter to send", "Enter 发送消息")}
                help={
                  v.enter
                    ? t("Shift + Enter for a new line.", "Shift + Enter 换行。")
                    : t(
                        "Enter for a new line, Ctrl / ⌘ + Enter to send.",
                        "Enter 换行，Ctrl / ⌘ + Enter 发送。",
                      )
                }
                on={v.enter}
                change={(enter) => save({ enter })}
              />
              <Switch
                name={t("Show execution steps", "显示执行步骤")}
                help={t(
                  "Show file operations and test runs in replies.",
                  "在回答中展示读写文件和测试的过程。",
                )}
                on={v.trace !== false}
                change={(trace) => save({ trace })}
              />
              <Pref
                name={t("Default permissions", "默认权限")}
                help={t("Applies to new sessions.", "只影响之后新建的会话。")}
              >
                <select
                  aria-label={t("Default permissions", "默认权限")}
                  value={v.permission ?? "ask"}
                  onChange={(e) =>
                    save({
                      permission:
                        e.target.value === "view"
                          ? "view"
                          : e.target.value === "plan"
                            ? "plan"
                            : "ask",
                    })
                  }
                >
                  <option value="ask">
                    {t("Ask when needed", "需要时询问")}
                  </option>
                  <option value="view">{t("Read only", "只读")}</option>
                  <option value="plan">{t("Plan", "规划模式")}</option>
                </select>
              </Pref>
              <h3>{t("Workspace", "工作台")}</h3>
              <Switch
                name={t("Expand project sidebar", "展开项目侧栏")}
                help={t(
                  "Keep projects visible on wide screens.",
                  "宽屏下保留项目和会话列表。",
                )}
                on={v.side !== false}
                change={(side) => {
                  d.fold(side);
                  save({ side });
                }}
              />
              <Pref
                name={t("Server", "服务器")}
                help={d.serverName + " · " + location.origin}
              >
                <button onClick={() => configure("servers")} className="border">
                  {t("Manage connections", "管理连接")}
                  {more}
                </button>
              </Pref>
              <Pref
                name={t("Language", "语言")}
                help={t(
                  "Use this language for the workbench.",
                  "选择工作台的显示语言。",
                )}
              >
                <select
                  aria-label={t("Language", "语言")}
                  value={v.zh ? "zh" : "en"}
                  onChange={(e) => save({ zh: e.target.value === "zh" })}
                >
                  <option value="zh">中文</option>
                  <option value="en">English</option>
                </select>
              </Pref>
            </>
          )}
          {key === "appearance" && (
            <>
              <h3>{t("Theme", "主题")}</h3>
              <div className="row">
                {["light", "dark", "system"].map((theme, i) => (
                  <button
                    key={theme}
                    className={"swatch " + (theme === v.theme ? "active" : "")}
                    onClick={() => save({ theme })}
                  >
                    <i className={"sample " + ["", "night", "auto"][i]} />
                    {
                      [
                        t("Light", "浅色"),
                        t("Dark", "深色"),
                        t("System", "跟随系统"),
                      ][i]
                    }
                  </button>
                ))}
              </div>
              <Pref
                name={t("Conversation font size", "对话字号")}
                help={t("Applies to message text only.", "仅调整消息正文。")}
              >
                <select
                  aria-label={t("Font size", "对话字号")}
                  value={v.size ?? 15}
                  onChange={(e) => save({ size: Number(e.target.value) })}
                >
                  {[14, 15, 17].map((size, i) => (
                    <option key={size} value={size}>
                      {
                        [
                          t("Small", "小"),
                          t("Default", "默认"),
                          t("Large", "大"),
                        ][i]
                      }{" "}
                      · {size}px
                    </option>
                  ))}
                </select>
              </Pref>
              <DisplayPreference />
              <Switch
                name={t("Reduce motion", "减少动态效果")}
                help={t(
                  "Disable transitions and spinning animations.",
                  "关闭窗口过渡和旋转动画。",
                )}
                on={!!v.still}
                change={(still) => save({ still })}
              />
            </>
          )}
          {key === "projects" && (
            <>
              <Pref name={d.serverName} help={location.origin}>
                <button className="primary" onClick={add}>
                  <Icon name="plus" />
                  {t("Add project", "添加项目")}
                </button>
              </Pref>
              {catalog.projects.map((p) => (
                <Pref
                  key={p.id}
                  name={p.name}
                  help={<ProjectFolder project={p} />}
                >
                  <button className="border" onClick={() => d.start(p)}>
                    {t("New session", "新建会话")}
                  </button>
                  <Tool
                    icon="more"
                    label={t("Project options", "项目选项")}
                    onClick={(e) =>
                      d.menu("project", e.currentTarget, undefined, p)
                    }
                  />
                </Pref>
              ))}
            </>
          )}
          {key === "agents" && <Agents />}
          {key === "servers" && <Servers />}
          {key === "policy" && <Policy />}
          {key === "members" && <Administration />}
          {key === "alerts" && (
            <>
              <Switch
                name={t("Session completion alerts", "会话完成提醒")}
                help={t(
                  "Show an in-app notice when another session finishes.",
                  "其他窗口完成任务时显示站内提示。",
                )}
                on={v.notify !== false}
                change={(notify) => save({ notify })}
              />
              <Pref
                name={t("System notifications", "系统通知")}
                help={
                  d.inbox.mode === "blocked"
                    ? t(
                        "Permission unavailable. In-app notifications are still available.",
                        "无法获取权限，仍可查看站内通知。",
                      )
                    : t(
                        "Only show a generic update for this tab until reload.",
                        "仅在本次页面打开期间显示通用提醒。",
                      )
                }
              >
                <button
                  className="border"
                  disabled={d.inbox.mode === "requesting"}
                  onClick={d.inbox.toggle}
                >
                  {d.inbox.mode === "enabled"
                    ? t("Disable system notifications", "关闭系统通知")
                    : t("Enable system notifications", "开启系统通知")}
                </button>
              </Pref>
              <Pref
                name={t("Pending requests", "待处理请求")}
                help={t(
                  "Approvals and questions stay until handled.",
                  "审批和提问会一直保留到处理完毕。",
                )}
              >
                <button className="border" onClick={() => d.menu("inbox")}>
                  {t("Open inbox", "打开收件箱")}
                </button>
              </Pref>
            </>
          )}
          {key === "shortcuts" &&
            [
              [
                t("Search sessions or run commands", "搜索会话或执行命令"),
                mod + " K",
              ],
              [t("New session in this project", "在当前项目新建会话"), "Alt N"],
              [t("Open project directory", "打开项目目录"), "Alt O"],
              [t("Toggle sidebar", "切换侧栏"), mod + " B"],
              [t("View changes", "打开变更"), "Alt D"],
              [
                t("Switch model in conversation", "在对话中切换模型"),
                mod + " Shift M",
              ],
              [
                t("Change agent in picker", "选择器内切换 Agent"),
                mod + " Shift ↑ / ↓",
              ],
              [
                t("Open alongside", "并排打开会话"),
                t("Shift + click", "Shift + 点击会话"),
              ],
              [t("Switch pane focus", "切换窗口焦点"), "F6"],
              [t("Files / commands", "引用文件 / 命令"), "@  /"],
              [
                t("Send message", "发送消息"),
                v.enter ? "Enter" : mod + " Enter",
              ],
              [
                t("Send and start a session", "发送并新建会话"),
                v.enter ? mod + " Enter" : "Alt Enter",
              ],
              [t("New line", "换行"), "Shift Enter"],
              [t("Back", "返回或取消选择"), "Esc"],
            ].map(([a, b]) => (
              <Pref key={a} name={a}>
                <kbd>{b}</kbd>
              </Pref>
            ))}
          {key === "account" && (
            <>
              <Pref name={user.username} help={location.host}>
                <span className="avatar">{user.username[0]}</span>
              </Pref>
              <Factor />
              <h3>{t("Signed-in devices", "登录设备")}</h3>
              <Administration own />
              <Pref
                name={t("Members and audit", "项目成员与审计")}
                help={t(
                  "Manage project access and review recent actions.",
                  "管理项目授权和查看记录。",
                )}
              >
                <button className="border" onClick={() => configure("members")}>
                  {t("Manage permissions", "管理权限")}
                </button>
              </Pref>
              <button className="border red mt" onClick={d.logout}>
                {t("Sign out", "退出登录")}
              </button>
            </>
          )}
        </div>
      </main>
    </section>
  );
}
function ProjectFolder({ project }: { project: Target }) {
  const { user, t } = useStudio();
  const [inspect, show] = useState(false);
  const data = useLoad(
    async (signal) =>
      inspect ? (await discover(user, project, signal, "codex")).root : null,
    project.workspaceId + inspect,
  );
  return inspect ? (
    (data?.value ?? (data ? t("Directory unavailable", "无法读取目录") : "…"))
  ) : (
    <button className="small mute" onClick={() => show(true)}>
      {t("View directory", "查看目录")}
    </button>
  );
}
function Agents() {
  const { catalog, t, menu } = useStudio();
  const [id, set] = useState(""),
    project = catalog.projects.find((p) => p.id === id) ?? catalog.projects[0];
  return project ? (
    <>
      {catalog.projects.length > 1 && (
        <Pref name={t("Project", "项目")}>
          <select
            value={project.id}
            aria-label={t("Project", "项目")}
            onChange={(e) => set(e.target.value)}
          >
            {catalog.projects.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
              </option>
            ))}
          </select>
        </Pref>
      )}
      <Defaults key={project.id} project={project} />
    </>
  ) : (
    <button className="primary" onClick={() => menu("add")}>
      {t("Add project", "添加项目")}
    </button>
  );
}
function Defaults({ project }: { project: Target }) {
  const { user, t, starts, serverName, start } = useStudio(),
    look = useLook(),
    pref = look.value.preferred;
  const [agent, choose] = useState<Provider>(
      providers.find((p) => p === pref?.agent) ?? "codex",
    ),
    [editing, showProfile] = useState<Profile>(),
    [retry, refresh] = useState(0);
  const report = useLoad(
    (signal) => discover(user, project, signal, agent),
    agent + retry,
  );
  const native = report?.value;
  const model =
    native?.models.find((m) => m.id === pref?.id) ?? native?.models[0];
  const effort =
    model?.efforts.find((e) => e === pref?.effort) ??
    model?.defaultEffort ??
    "";
  function apply(preferred: NonNullable<typeof pref>) {
    // An empty launch screen can cache the previous automatic choice.
    // Compositions with text or attachments retain their original target.
    for (const [workspace, entry] of starts)
      if (!entry.draft && !entry.files.length) starts.delete(workspace);
    const next = { ...look.value, preferred };
    if (!look.save(next)) look.choose(next);
  }
  function save(id: string, level: string) {
    apply({ agent, id, effort: level });
  }
  const [requested, requestDefault] = useState<Provider>();
  useEffect(() => {
    if (requested === agent && native?.status === "ready" && model) {
      requestDefault(undefined);
      save(model.id, effort);
    }
  }, [requested, agent, report]);
  function addProfile() {
    if (!native || !model) return;
    const slot = [1, 2].find((n) => !native.profiles.some((p) => p.slot === n));
    if (!slot)
      return toast(t("Both profile slots are in use.", "两个配置位均已使用。"));
    showProfile({ ...profileOf(native, model, effort), slot, name: "" });
  }
  return (
    <>
      <Pref
        name={t("Default agent", "默认 Agent")}
        help={t(
          "You can also switch in the workspace.",
          "工作台内也可以随时切换。",
        )}
      >
        <select
          value={agent}
          aria-label={t("Default agent", "默认 Agent")}
          onChange={(e) => {
            const next = e.target.value as Provider;
            choose(next);
            requestDefault(next);
          }}
        >
          {providers.map((p) => (
            <option key={p} value={p}>
              {agentNames[p]}
            </option>
          ))}
        </select>
      </Pref>
      {!report ? (
        <i className="spin" />
      ) : !model || !native ? (
        <div className="banner">
          {requested && t("Default unchanged. ", "尚未更改默认 Agent。")}
          {reason(native?.status, t, agentNames[agent])}
          <button onClick={() => refresh((n) => n + 1)}>
            {t("Recheck", "重新检查")}
          </button>
        </div>
      ) : (
        <>
          <Pref name={t("Default model", "默认模型")} help={agentNames[agent]}>
            <select
              value={model.id}
              aria-label={t("Default model", "默认模型")}
              onChange={(e) => {
                const m = native.models.find((m) => m.id === e.target.value)!;
                save(m.id, m.defaultEffort);
              }}
            >
              {native.models.map((m) => (
                <option key={m.id}>{m.id}</option>
              ))}
            </select>
          </Pref>
          <Pref
            name={t("Thinking level", "思考强度")}
            help={t("Initial setting for new sessions.", "新会话的起始设置。")}
          >
            <select
              value={effort}
              aria-label={t("Thinking level", "思考强度")}
              onChange={(e) => save(model.id, e.target.value)}
            >
              {model.efforts.map((l) => (
                <option key={l} value={l}>
                  {level(l, t)}
                </option>
              ))}
            </select>
          </Pref>
        </>
      )}
      <div className="between">
        <h3>{t("Connection profiles", "连接配置")}</h3>
        {native?.canManage && agent === "codex" && (
          <button className="border" onClick={addProfile} disabled={!model}>
            <Icon name="plus" />
            {t("New profile", "新增配置")}
          </button>
        )}
      </div>
      <p className="info">
        {t(
          "Keep model configurations for separate sessions. Credentials stay on the execution host.",
          "保留多套模型组合，打开独立会话。登录信息留在执行主机。",
        )}
      </p>
      {native?.profiles.map((p) => (
        <Pref
          key={p.slot}
          name={p.name}
          help={
            agentNames[agent] + " · " + p.model + " · " + level(p.effort, t)
          }
        >
          {native.canManage && agent === "codex" && (
            <Tool
              icon="edit"
              label={t("Edit profile", "编辑配置")}
              onClick={() => showProfile(p)}
            />
          )}
          <button
            className="border"
            onClick={() => {
              if (!available(native, p))
                return toast(
                  t("Recheck this profile before use.", "请先核对配置。"),
                );
              const draft = starts.get(project.workspaceId);
              if (draft?.draft || draft?.files.length)
                return toast(
                  t(
                    "Finish the draft in this project before starting with another profile.",
                    "请先处理当前项目的草稿，再使用其他配置新建会话。",
                  ),
                );
              apply({
                agent,
                id: p.model,
                effort: p.effort,
                slot: p.slot,
                revision: p.revision,
                project: project.id,
              });
              start(project);
            }}
          >
            {t("New session", "新建会话")}
          </button>
        </Pref>
      ))}
      {editing && native?.canManage && agent === "codex" && (
        <ProfileEditor
          initial={editing}
          native={native}
          project={project}
          close={() => {
            showProfile(undefined);
            refresh((n) => n + 1);
          }}
        />
      )}
      <h3>
        {serverName}
        {t(" agents", " 上的 Agent")}
      </h3>
      {providers.map((provider) => (
        <HostAgent
          key={provider}
          provider={provider}
          project={project}
          current={pref?.agent ?? "codex"}
          activate={(id, effort) => {
            requestDefault(undefined);
            choose(provider);
            apply({ agent: provider, id, effort });
          }}
        />
      ))}
    </>
  );
}
function ProfileEditor({
  initial,
  native,
  project,
  close,
}: {
  initial: Profile;
  native: Native;
  project: Target;
  close: () => void;
}) {
  const { t, user } = useStudio();
  const [item, edit] = useState(initial);
  const [busy, wait] = useState(false),
    [result, report] = useState<
      "ready" | "unavailable" | "unknown" | "stale"
    >();
  const [ctl] = useState(() => new AbortController());
  useEffect(() => () => ctl.abort(), [ctl]);
  const model = native.models.find((m) => m.id === item.model);
  const locked = busy || result === "unknown" || result === "stale";
  const set = (v: Profile) => {
    edit(v);
    report(undefined);
  };
  async function request(save: boolean) {
    if (locked) return;
    wait(true);
    try {
      const response = await discover(user, project, ctl.signal, "codex");
      const slot = response.profiles.find((p) => p.slot === initial.slot);
      if (
        (slot?.revision ?? 0) !== initial.revision ||
        response.root !== native.root ||
        response.host !== native.host
      ) {
        report("stale");
        return;
      }
      if (!response.canManage || !available(response, item)) throw Error();
      if (save) {
        const updated = await discover(user, project, ctl.signal, "codex", {
          action: "save",
          profile: item,
        });
        if (
          !updated.canManage ||
          updated.host !== native.host ||
          updated.root !== native.root ||
          !available(updated, item)
        )
          throw Error();
      }
      if (save) close();
      else report("ready");
    } catch {
      report(save ? "unknown" : "unavailable");
    } finally {
      wait(false);
    }
  }
  return (
    <Popup title={t("Agent profile", "Agent 配置")} close={close} busy={busy}>
      <label>
        {t("Profile name", "配置名称")}
        <input
          className="field"
          value={item.name}
          maxLength={80}
          disabled={locked}
          onChange={(e) => set({ ...item, name: e.target.value })}
        />
      </label>
      <label>
        Agent
        <select className="field" disabled value={native.provider}>
          <option value={native.provider}>{agentNames[native.provider]}</option>
        </select>
      </label>
      <label>
        {t("Model", "模型")}
        <select
          className="field"
          value={model?.id ?? ""}
          disabled={locked}
          onChange={(e) => {
            const m = native.models.find((v) => v.id === e.target.value);
            if (m)
              set({
                ...item,
                model: m.id,
                serviceRevision: m.serviceRevision,
                effort: m.defaultEffort,
              });
          }}
        >
          {!model && (
            <option value="" disabled>
              {item.model}
            </option>
          )}
          {native.models.map((m) => (
            <option key={m.id}>{m.id}</option>
          ))}
        </select>
      </label>
      <label>
        {t("Thinking level", "思考强度")}
        <select
          className="field"
          disabled={locked}
          value={item.effort}
          onChange={(e) => set({ ...item, effort: e.target.value })}
        >
          {model?.efforts.map((v) => (
            <option key={v} value={v}>
              {level(v, t)}
            </option>
          ))}
        </select>
      </label>
      <div className="between mt">
        <button
          className="border"
          disabled={locked}
          onClick={() => request(false)}
        >
          <Icon name="retry" />
          {t("Check profile", "探测配置")}
        </button>
        <button
          className="primary"
          disabled={locked || !item.name.trim() || !available(native, item)}
          onClick={() => request(true)}
        >
          {t("Save profile", "保存配置")}
        </button>
      </div>
      {result && (
        <div role="status" className="banner">
          {result === "ready"
            ? t(
                "Host reports this selection available.",
                "主机报告该模型和思考强度可用。",
              )
            : result === "stale"
              ? t(
                  "Profile changed. Close to review the latest settings.",
                  "配置已变化，请关闭后核对最新配置。",
                )
              : result === "unknown"
                ? t(
                    "Save unconfirmed. Close to refresh the profiles.",
                    "无法确认保存结果，请关闭后核对配置。",
                  )
                : t(
                    "Host cannot confirm this selection.",
                    "主机无法核实此配置。",
                  )}
        </div>
      )}
    </Popup>
  );
}
function HostAgent({
  provider,
  project,
  current,
  activate,
}: {
  provider: Provider;
  project: Target;
  current: string;
  activate: (id: string, effort: string) => void;
}) {
  const { t, user } = useStudio();
  const [retry, setRetry] = useState(0);
  const result = useLoad(
    (signal) => discover(user, project, signal, provider),
    project.id + provider + retry,
  );
  const data = result?.value,
    model = data?.status === "ready" ? data.models[0] : undefined;
  return (
    <Pref
      name={agentNames[provider]}
      help={
        !result
          ? "…"
          : model
            ? data!.models.map((m) => m.id).join(" · ")
            : reason(data?.status, t, agentNames[provider])
      }
    >
      {model ? (
        provider === current ? (
          <span className="green">{t("Default", "当前默认")}</span>
        ) : (
          <button
            className="border"
            onClick={() => activate(model.id, model.defaultEffort)}
          >
            {t("Set default", "设为默认")}
          </button>
        )
      ) : (
        <button
          className="border"
          disabled={!result}
          onClick={() => setRetry(retry + 1)}
        >
          {t("Recheck", "重新检查")}
        </button>
      )}
    </Pref>
  );
}
function Servers() {
  const d = useStudio(),
    { user, t } = d;
  const look = useLook();
  const servers = [
    { url: location.origin, name: d.serverName },
    ...(look.value.servers ?? []).filter(
      (item) => destination(item.url, location.href) === item.url,
    ),
  ];
  const [url, edit] = useState<string>();
  const [prior, change] = useState("");
  const [name, label] = useState("");
  function select(url = "", name = "") {
    change(url);
    edit(url);
    label(name);
  }
  function save(next: typeof servers) {
    const prefs = { ...look.value, servers: next };
    if (!look.save(prefs)) {
      look.choose(prefs);
      toast(t("Saved for this tab only.", "仅保存在当前标签页。"));
    }
  }
  const current = prior === location.origin;
  const addr = current
    ? location.origin
    : url && destination(url, location.href);
  return (
    <>
      <h3>{t("Current connection", "当前连接")}</h3>
      <Pref name={d.serverName} help={location.origin + " · " + user.username}>
        <span className="row small">
          {!d.offline && <i className="dot" />}
          {d.offline ? t("Offline", "离线") : t("Connected", "已连接")}
        </span>
        <button
          className="border"
          onClick={d.offline ? () => void d.refresh() : d.logout}
        >
          {d.offline
            ? t("Reconnect", "重新连接")
            : t("Disconnect and sign out", "断开连接并退出")}
        </button>
      </Pref>
      <Pref
        name={t("Run policy", "服务器运行策略")}
        help={t(
          "Concurrency, approvals and restart recovery",
          "并发与回收、审批超时、重启恢复",
        )}
      >
        <button className="border" onClick={() => d.configure("policy")}>
          {t("Manage policy", "管理策略")}
          {more}
        </button>
      </Pref>
      <h3>{t("Saved servers", "已保存的服务器")}</h3>
      {servers.map((item) => (
        <Pref key={item.url} name={item.name || item.url} help={item.url}>
          {item.url === location.origin ? (
            <span className="green small">{t("In use", "正在使用")}</span>
          ) : (
            <button
              className="border"
              onClick={() =>
                window.open(item.url, "_blank", "noopener,noreferrer")
              }
            >
              {t("Connect", "连接")}
            </button>
          )}
          <Tool
            icon="edit"
            label={t("Edit ", "编辑 ") + (item.name || item.url)}
            onClick={() => select(item.url, item.name)}
          />
        </Pref>
      ))}
      {url === undefined ? (
        <button className="border mt" onClick={() => select()}>
          <Icon name="plus" />
          {t("Add server", "添加服务器")}
        </button>
      ) : (
        <div className="banner">
          <b>
            {prior
              ? t("Edit connection", "编辑连接")
              : t("Add server", "添加服务器")}
          </b>
          <p className="info">
            {t(
              "Connections open in a separate tab. Your drafts and history stay on this server.",
              "连接将在新标签页打开。当前服务器的草稿和历史保留在原处。",
            )}
          </p>
          <label>
            {t("Server address", "服务器地址")}
            <input
              className="field"
              value={url}
              readOnly={current}
              autoComplete="off"
              placeholder="https://studio.example.test"
              onChange={(e) => edit(e.target.value)}
            />
          </label>
          <label>
            {t("Display name (optional)", "显示名称（可选）")}
            <input
              className="field"
              value={name}
              maxLength={80}
              onChange={(e) => label(e.target.value)}
            />
          </label>
          {!!url && !addr && (
            <p role="alert" className="small red">
              {t(
                "Enter a different HTTPS server origin or a loopback port, without a path.",
                "请输入其他 HTTPS 服务地址或本机回环端口，不含路径。",
              )}
            </p>
          )}
          <div className="actions">
            {prior && !current && (
              <button
                className="red"
                onClick={() => {
                  save(servers.filter((item) => item.url !== prior));
                  edit(undefined);
                }}
              >
                {t("Remove connection", "移除连接")}
              </button>
            )}
            <button onClick={() => edit(undefined)}>
              {t("Cancel", "取消")}
            </button>
            <button
              className="primary"
              disabled={!addr}
              onClick={() => {
                if (!addr) return;
                save([
                  ...servers.filter(
                    (item) => item.url !== prior && item.url !== addr,
                  ),
                  { url: addr, name: name.trim() },
                ]);
                edit(undefined);
                if (!prior) window.open(addr, "_blank", "noopener,noreferrer");
              }}
            >
              {prior ? t("Save", "保存") : t("Save and connect", "保存并连接")}
            </button>
          </div>
        </div>
      )}
      <div className="banner mute">
        {t(
          "Switching shows only the selected server’s projects and sessions. Your drafts and history stay on the original server.",
          "切换连接后，只显示所选服务器的项目和会话。原服务器的草稿和历史保留在原处。",
        )}
      </div>
    </>
  );
}
function Confirm({
  title,
  children,
  proof,
  close,
  act,
}: {
  title: string;
  children: ReactNode;
  proof: boolean;
  close: () => void;
  act: (fields: FormData, signal: AbortSignal) => Promise<void>;
}) {
  const t = useText(),
    [busy, wait] = useState(false),
    [error, fail] = useState(false);
  const [ctl] = useState(() => new AbortController());
  useEffect(() => () => ctl.abort(), [ctl]);
  return (
    <Popup title={title} close={close} busy={busy}>
      <form
        onSubmit={async (e) => {
          e.preventDefault();
          if (busy) return;
          const fields = new FormData(e.currentTarget);
          e.currentTarget.reset();
          wait(true);
          try {
            await act(fields, ctl.signal);
            close();
          } catch {
            fail(true);
          } finally {
            wait(false);
          }
        }}
      >
        {children}
        {proof && (
          <>
            <label>
              {t("Current password", "当前密码")}
              <input
                type="password"
                className="field"
                name="password"
                autoComplete="current-password"
                required
              />
            </label>
            <label>
              {t(
                "Verification or recovery code if enabled",
                "验证码或恢复码（如已启用）",
              )}
              <input
                name="factor"
                className="field"
                autoComplete="one-time-code"
              />
            </label>
          </>
        )}
        {error && (
          <div className="banner red" role="alert">
            {t(
              "Could not verify the result. Check current state before retrying.",
              "无法核实结果，请先核对当前状态。",
            )}
          </div>
        )}
        <div className="actions">
          <button type="button" disabled={busy} onClick={close}>
            {t("Cancel", "取消")}
          </button>
          <button disabled={busy || error} className="primary">
            {t("Confirm", "确认")}
          </button>
        </div>
      </form>
    </Popup>
  );
}
function Policy() {
  const { t, user, configure, serverName } = useStudio(),
    [retry, refresh] = useState(0),
    [conflict, flagConflict] = useState(false),
    [draft, edit] = useState<policy.Draft>({}),
    [preview, review] = useState<policy.Changes>();
  const data = useLoad(
    (signal) => policy.loadSettings(user, signal),
    String(retry),
  );
  const view = data?.value;
  const labels = {
    activeTurns: t("Concurrent turns", "并行轮次"),
    residentAgents: t("Resident agents", "常驻实例"),
    idleMinutes: t("Idle timeout (minutes)", "空闲回收"),
    disconnect: t("On disconnect", "最后一个控制端离开"),
    disconnectGraceSeconds: t("Grace period (seconds)", "宽限秒数"),
    approval: t("Pending approvals", "审批策略"),
    approvalTimeoutMinutes: t("Approval timeout (minutes)", "审批超时"),
    restart: t("Restart recovery", "重启策略"),
    history: t("History", "历史保留"),
  };
  const choices: Record<string, string> = {
    continue: t("Continue", "继续运行"),
    interrupt: t("Interrupt after grace", "宽限期后中断"),
    wait: t("Wait", "保持等待"),
    deny: t("Deny on timeout", "超时拒绝"),
    resumeRecoverable: t("Resume recoverable work", "恢复可恢复的工作"),
    historyOnly: t("History only", "仅恢复历史"),
    longTerm: t("Long term", "长期"),
  };
  const hints = {
    activeTurns: t("Limit concurrent turns.", "限制同时运行的轮次。"),
    residentAgents: t(
      "Limit resident agent instances.",
      "控制可保留的 Agent 实例数量。",
    ),
    idleMinutes: t(
      "Release agents after this many idle minutes.",
      "空闲达到指定分钟数后释放实例。",
    ),
    disconnect: t(
      "A turn may stop after the grace period.",
      "宽限期后可能中断当前任务。",
    ),
    disconnectGraceSeconds: t(
      "Starts when the last controller disconnects.",
      "从最后一个控制端断开开始计时。",
    ),
    approval: t(
      "Timeout applies to new requests only.",
      "超时拒绝仅影响新发起的审批。",
    ),
    approvalTimeoutMinutes: t(
      "Deny after this many minutes.",
      "等待达到指定分钟数后自动拒绝。",
    ),
    restart: t(
      "Unknown outcomes still require review.",
      "结果未知的操作始终需要核对。",
    ),
    history: t(
      "Subject to this service’s storage rules.",
      "按此服务的存储规则执行。",
    ),
  };
  if (!view)
    return !data ? (
      <i className="spin" />
    ) : (
      <div className="banner">
        {t("Check administrator access.", "请核对管理员权限。")}
        <button onClick={() => refresh((n) => n + 1)}>
          {t("Retry", "重试")}
        </button>
      </div>
    );
  return (
    <>
      <div className="introcard">
        <Icon name="monitor" />
        <div className="grow">
          <b>{location.host}</b>
          <p>
            {location.origin} ·{" "}
            <span>
              {t("Server revision", "服务器版本")} · {view.revision}
            </span>
          </p>
        </div>
        <button className="border" onClick={() => configure("servers")}>
          {t("Switch connection", "切换连接")}
        </button>
      </div>
      {conflict && (
        <div className="banner" role="alert">
          {t(
            "Conflict. Review the updated host limits before saving.",
            "主机限制已变化，请重新核对后再保存。",
          )}
        </div>
      )}
      {view.fields.map((f) => {
        const key = f.key,
          value = draft[key] === null ? f.initial : (draft[key] ?? f.value);
        function update(value: string | null) {
          edit({ ...draft, [key]: value });
        }
        return (
          <Fragment key={key}>
            {key === "activeTurns" ? (
              <h3>{t("Resources and concurrency", "资源与并发")}</h3>
            ) : key === "disconnect" ? (
              <h3>{t("Offline and approvals", "离线与审批")}</h3>
            ) : key === "restart" ? (
              <h3>{t("Restart and history", "重启与历史")}</h3>
            ) : null}
            <Pref
              name={labels[key]}
              help={[
                hints[key] +
                  ("min" in f.limits
                    ? t(" Range ", " 范围 ") + f.limits.min + "–" + f.limits.max
                    : ""),
                f.overridden || f.value !== f.effective
                  ? t("Effective", "生效值") +
                    " · " +
                    (choices[String(f.effective)] ??
                      String(f.effective ?? f.value))
                  : "",
                f.overridden ? t("Saved", "已保存") + " · " + f.value : "",
                "host" in f.limits && f.limits.host !== null
                  ? t("Host limit", "主机上限") + " " + f.limits.host
                  : "",
              ]
                .filter(Boolean)
                .join(" · ")}
            >
              {"choices" in f.limits ? (
                <select
                  aria-label={labels[key]}
                  value={value}
                  disabled={!f.editable}
                  onChange={(e) => update(e.target.value)}
                >
                  {f.limits.choices.map((v) => (
                    <option key={v} value={v}>
                      {choices[v] ?? v}
                    </option>
                  ))}
                </select>
              ) : (
                <input
                  aria-label={labels[key]}
                  className="field number"
                  id={"policy-" + key}
                  type="number"
                  min={f.limits.min}
                  max={f.limits.max}
                  value={value}
                  disabled={!f.editable}
                  onChange={(e) => update(e.target.value)}
                />
              )}
              {f.editable && (
                <Tool
                  icon="retry"
                  label={
                    t("Reset", "恢复默认") +
                    " · " +
                    (choices[String(f.initial)] ?? f.initial)
                  }
                  disabled={!f.overridden && draft[key] === undefined}
                  onClick={() => update(null)}
                />
              )}
            </Pref>
          </Fragment>
        );
      })}
      <div className="between policyFooter">
        <button
          onClick={() => {
            edit({});
            refresh((n) => n + 1);
          }}
        >
          {Object.keys(draft).length
            ? t("Undo edits", "撤销编辑")
            : t("Refresh", "刷新")}
        </button>
        <button
          className="primary"
          disabled={!Object.keys(draft).length}
          onClick={() => {
            try {
              const updates = policy.changes(view.fields, draft);
              if (Object.keys(updates).length) review(updates);
              else toast(t("No changes to save", "没有待保存的更改"));
            } catch {
              for (const f of view.fields) {
                if (!("min" in f.limits)) continue;
                const input = document.getElementById("policy-" + f.key);
                if (
                  input instanceof HTMLInputElement &&
                  (!input.checkValidity() || !/^[0-9]+$/.test(input.value))
                ) {
                  input.focus();
                  toast(
                    labels[f.key] +
                      t(" requires an integer in ", " 需填写 ") +
                      f.limits.min +
                      "–" +
                      f.limits.max +
                      t("", " 的整数"),
                  );
                  return;
                }
              }
              toast(t("Check the allowed ranges.", "请核对输入范围。"));
            }
          }}
        >
          {t("Review changes", "复核更改")}
        </button>
      </div>
      {preview && (
        <Confirm
          title={t("Review runtime policy", "复核运行策略")}
          proof
          close={() => review(undefined)}
          act={async (fields, signal) => {
            const proof = await policy.authorize(user, fields, signal);
            const recent = await policy.loadSettings(user, signal);
            if (JSON.stringify(recent) !== JSON.stringify(view)) {
              flagConflict(true);
              refresh((n) => n + 1);
              return;
            }
            await policy.saveSettings(
              user,
              view.revision,
              preview,
              proof,
              signal,
            );
            edit({});
            flagConflict(false);
            refresh((n) => n + 1);
          }}
        >
          <p>
            {t(
              "This change affects all members on ",
              "此次更改将影响以下主机上的所有成员",
            )}{" "}
            {serverName}{" "}
            {serverName !== location.host && <span>({location.host})</span>}
          </p>
          {view.fields
            .filter((f) => f.key in preview)
            .map((f) => (
              <div className="resultLine" key={f.key}>
                <b>{labels[f.key]}</b>
                <div className="row">
                  {choices[String(f.value)] ?? f.value} {more}{" "}
                  <strong className="accent">
                    {choices[String(preview[f.key] ?? f.initial)] ??
                      preview[f.key] ??
                      f.initial}
                  </strong>
                </div>
                <small>{hints[f.key]}</small>
                {["activeTurns", "residentAgents"].includes(f.key) && (
                  <small>
                    {t("Projected limit", "预计上限")} ·{" "}
                    {policy.projectedLimit(f, preview[f.key]!)}
                  </small>
                )}
              </div>
            ))}
        </Confirm>
      )}
    </>
  );
}
type Directory = Extract<admin.View, { area: "accounts" }>;
type Account = Directory["items"][number];
const roleNames = { Admin: "管理员", Member: "成员", Viewer: "查看者" };
const scopes = {
  view: "只读",
  execute: "执行",
  gitWrite: "写入 Git",
  executeAndGitWrite: "执行和写入 Git",
};
function ProjectPermission({
  project,
  accounts,
  close,
  done,
}: {
  project: Directory["projects"][number];
  accounts: Account[];
  close: () => void;
  done: () => void;
}) {
  const { user, t } = useStudio();
  const [id, select] = useState(
    accounts.find((a) => a.name !== user.username && !a.disabled)?.id ??
      accounts.find((a) => !a.disabled)?.id,
  );
  const [scope, set] = useState<string>();
  const [busy, wait] = useState(false);
  const [retry, reload] = useState(0);
  const [error, fail] = useState(false);
  const [ctl] = useState(() => new AbortController());
  useEffect(() => () => ctl.abort(), [ctl]);
  const access = useLoad(
    (signal) => admin.membership(user, project.id, signal),
    project.id + retry,
  );
  const data = access?.value;
  const account = accounts.find((a) => a.id === id && !a.disabled);
  const current = (id && data?.grants.get(id)) || "";
  const refresh = () => {
    fail(false);
    set(undefined);
    reload((n) => n + 1);
  };
  return (
    <Popup
      title={t("Edit project access", "修改项目权限")}
      close={close}
      busy={busy}
    >
      <p>
        {project.name} · {account?.name}
      </p>
      {accounts.length > 1 && (
        <label>
          {t("Member", "成员")}
          <select
            className="field"
            value={id}
            disabled={busy}
            onChange={(e) => {
              select(e.target.value);
              set(undefined);
            }}
          >
            {accounts.map((a) => (
              <option key={a.id} value={a.id} disabled={a.disabled}>
                {a.name}
              </option>
            ))}
          </select>
        </label>
      )}
      {!access ? (
        <i className="spin" />
      ) : !data || error ? (
        <div className="banner" role="alert">
          {t(
            "Verify the current access before continuing.",
            "请重新核对当前授权范围。",
          )}
          <button onClick={refresh}>{t("Recheck", "重新检查")}</button>
        </div>
      ) : (
        <>
          <label>
            {t("Access scope", "授权范围")}
            <select
              className="field"
              disabled={busy || !account}
              value={scope ?? current}
              onChange={(e) => set(e.target.value)}
            >
              {admin.scopes.map((v) => (
                <option value={v} key={v}>
                  {t(v, scopes[v])}
                </option>
              ))}
              <option value="">{t("No access", "无访问权限")}</option>
            </select>
          </label>
          <div className="banner">
            {t(
              "Execution shares the host environment. Removing project access also withdraws session access in this project.",
              "允许执行将共享主机工作环境。撤销项目访问会同时撤销该成员在此项目的会话查看权限。",
            )}
          </div>
          <div className="actions">
            <button disabled={busy} onClick={close}>
              {t("Cancel", "取消")}
            </button>
            <button
              className="primary"
              disabled={
                !account || busy || scope === undefined || scope === current
              }
              onClick={async () => {
                if (!account || scope === undefined || busy) return;
                wait(true);
                try {
                  await admin.apply(
                    user,
                    {
                      action: "membership",
                      account,
                      project: project.id,
                      name: project.name,
                      revision: data.acl,
                      scope: admin.scopes.find((v) => v === scope) ?? null,
                    },
                    null,
                    ctl.signal,
                  );
                  if (!ctl.signal.aborted) done();
                } catch {
                  fail(true);
                } finally {
                  wait(false);
                }
              }}
            >
              {t("Apply changes", "确认应用")}
            </button>
          </div>
        </>
      )}
    </Popup>
  );
}
function Audit() {
  const { user, t } = useStudio();
  const [cursor, page] = useState<string | null>(null);
  const [version, retry] = useState(0);
  const result = useLoad(
    (signal) => admin.load(user, { area: "audit" }, cursor, signal),
    JSON.stringify([cursor, version]),
  );
  const view = result?.value;
  return (
    <>
      <h3>{t("Audit log", "审计记录")}</h3>
      <p className="info">
        {t("Recent actions on this host.", "仅列出这台主机上的最近操作。")}
      </p>
      {!result ? (
        <i className="spin" />
      ) : view?.area !== "audit" ? (
        <button className="border" onClick={() => retry((n) => n + 1)}>
          {t("Recheck audit access", "重新核对审计权限")}
        </button>
      ) : (
        <>
          {!view.items.length && (
            <div className="banner mute">
              {t("No changes recorded", "还没有修改记录")}
            </div>
          )}
          {view.items.map((item) => (
            <details key={item.id}>
              <summary>
                <Pref
                  name={item.action}
                  help={item.decision + " · " + item.reason}
                >
                  <small>{new Date(item.at).toLocaleString()}</small>
                </Pref>
              </summary>
              <pre className="terminal">{JSON.stringify(item, null, 2)}</pre>
            </details>
          ))}
          {view.next && (
            <button onClick={() => page(view.next)}>
              {t("Next", "下一页")}
            </button>
          )}
          {cursor && (
            <button onClick={() => page(null)}>
              {t("First page", "第一页")}
            </button>
          )}
        </>
      )}
    </>
  );
}
function Administration({ own = false }: { own?: boolean }) {
  const { user, t, expire, refresh: reloadCatalog } = useStudio();
  const [query, open] = useState<admin.Query>(
      own ? { area: "devices", owner: null } : { area: "accounts" },
    ),
    [cursor, page] = useState<string | null>(null),
    [retry, refresh] = useState(0),
    [plan, review] = useState<admin.Plan>(),
    [selected, manage] = useState<Account>(),
    [project, access] = useState<Directory["projects"][number]>();
  const data = useLoad(
    (signal) => admin.load(user, query, cursor, signal),
    JSON.stringify([query, cursor, retry]),
  );
  const view = data?.value;
  function go(query: admin.Query) {
    page(null);
    manage(undefined);
    access(undefined);
    open(query);
    refresh((n) => n + 1);
  }
  return (
    <>
      {!own && <h3>{t("Members and project access", "成员与项目权限")}</h3>}
      {!own && query.area === "devices" && (
        <button className="border" onClick={() => go({ area: "accounts" })}>
          {t("Back to members", "返回成员列表")}
        </button>
      )}
      {!view ? (
        !data ? (
          <i className="spin" />
        ) : (
          <button className="border" onClick={() => go(query)}>
            {t("Check permissions and retry", "核对权限并重试")}
          </button>
        )
      ) : view.area === "accounts" ? (
        <>
          {view.items.map((account) => (
            <Pref
              key={account.id}
              name={account.name}
              help={
                account.disabled
                  ? t("Disabled", "已停用")
                  : account.name === user.username
                    ? t("Signed in", "当前登录") +
                      " · " +
                      t(account.role, roleNames[account.role])
                    : t(account.role, roleNames[account.role]) +
                      " · " +
                      location.host
              }
            >
              <button
                className="avatar"
                aria-label={
                  t("Manage account", "管理账号") + " · " + account.name
                }
                onClick={() => manage(account)}
              >
                {Array.from(account.name)[0]?.toUpperCase()}
              </button>
            </Pref>
          ))}
          <p className="info mt">
            {t(
              "Project access and private session sharing are separate. Members must trust each other to share execution.",
              "项目权限与私有会话的分享范围分别管理。共享执行环境要求成员相互信任。",
            )}
          </p>
          {!view.projects.length && (
            <p className="info">
              {t("No projects on this host.", "当前主机还没有项目。")}
            </p>
          )}
          {view.projects.map((p) => (
            <Pref
              key={p.id}
              name={p.name}
              help={t(
                "Choose a member to review their access.",
                "可按成员查看授权范围。",
              )}
            >
              <button className="border" onClick={() => access(p)}>
                {t("Edit access", "修改权限")}
              </button>
            </Pref>
          ))}
          <Audit key={retry} />
          {project && (
            <ProjectPermission
              key={project.id}
              project={project}
              accounts={view.items}
              close={() => access(undefined)}
              done={() => {
                go(query);
                void reloadCatalog();
              }}
            />
          )}
          {selected && (
            <Popup title={selected.name} close={() => manage(undefined)}>
              <Pref name={t("Role", "角色")} help={selected.id}>
                <select
                  aria-label={t("Role", "角色")}
                  value={selected.role}
                  disabled={selected.disabled}
                  onChange={(e) => {
                    manage(undefined);
                    review({
                      action: "role",
                      account: selected,
                      role: admin.roles.find((v) => v === e.target.value)!,
                    });
                  }}
                >
                  {admin.roles.map((role) => (
                    <option key={role} value={role}>
                      {t(role, roleNames[role])}
                    </option>
                  ))}
                </select>
              </Pref>
              <div className="actions">
                <button
                  className="border"
                  onClick={() => go({ area: "devices", owner: selected })}
                >
                  {t("Devices", "设备")}
                </button>
                <button
                  className="red"
                  disabled={selected.disabled}
                  onClick={() => {
                    manage(undefined);
                    review({ action: "disable", account: selected });
                  }}
                >
                  {t("Disable", "停用")}
                </button>
              </div>
            </Popup>
          )}
        </>
      ) : view.area === "devices" ? (
        !own && !view.admin ? (
          <div className="banner">
            {t(
              "Only administrators can manage members and view audit records.",
              "仅管理员可以管理成员和查看审计记录。",
            )}
          </div>
        ) : (
          <>
            {view.owner && <h3>{view.owner.name}</h3>}
            {[...view.items]
              .sort((a, b) => Number(b.current) - Number(a.current))
              .map((device) => (
                <Pref
                  key={device.id}
                  name={
                    (device.kind === "web" ? "Web" : "CLI") +
                    " · " +
                    (device.current
                      ? t("This device", "当前设备")
                      : device.device.slice(0, 12))
                  }
                  help={
                    device.current
                      ? location.host
                      : t("Signed in", "登录时间") +
                        " · " +
                        new Date(device.created).toLocaleString()
                  }
                >
                  {device.current ? (
                    <span className="green small">{t("Online", "在线")}</span>
                  ) : (
                    <button
                      className="border"
                      onClick={() =>
                        review({
                          action: "revokeDevice",
                          owner: view.owner,
                          device,
                        })
                      }
                    >
                      {t("Revoke access", "撤销访问")}
                    </button>
                  )}
                </Pref>
              ))}
          </>
        )
      ) : null}
      {view?.next && (
        <button className="border" onClick={() => page(view.next)}>
          {t("Next", "下一页")}
        </button>
      )}
      {cursor && (
        <button onClick={() => page(null)}>{t("First page", "第一页")}</button>
      )}
      {plan && (
        <Confirm
          title={t("Review access change", "核对权限变更")}
          proof={plan.action !== "membership"}
          close={() => review(undefined)}
          act={async (fields, signal) => {
            const proof =
              plan.action === "membership"
                ? null
                : await policy.authorize(user, fields, signal, plan.action);
            await admin.apply(user, plan, proof, signal);
            if (plan.action === "revokeDevice" && plan.device.current) expire();
            else go(query);
          }}
        >
          <p>
            {plan.action === "revokeDevice"
              ? [
                  plan.owner?.name ?? user.username,
                  plan.device.kind,
                  plan.device.device,
                  t("Revoke", "撤销"),
                ].join(" · ")
              : plan.account.name +
                " → " +
                (plan.action === "role"
                  ? plan.role
                  : plan.action === "disable"
                    ? t("Disable", "停用")
                    : plan.name +
                      " · " +
                      (plan.scope ?? t("No access", "无权限")))}
          </p>
        </Confirm>
      )}
    </>
  );
}
function Factor() {
  const { user, t, expire, recovery } = useStudio();
  const [open, show] = useState(false),
    [busy, wait] = useState(false),
    [failed, fail] = useState(false),
    [pair, set] = useState<{ id: string; secret: string }>();
  const result = useLoad(
    async (signal) =>
      request("auth/factor", user, undefined, undefined, undefined, signal),
    user.deviceId,
  );
  const enabled = result?.value?.enabled;
  function close() {
    if (pair)
      void request("auth/factor", user, {
        action: "cancel",
        challengeId: pair.id,
      }).catch(() => {});
    set(undefined);
    show(false);
    fail(false);
  }
  return (
    <Pref
      name={t("Two-factor authentication", "双因素验证")}
      help={
        enabled === true
          ? t("Enabled", "已启用")
          : t("Authenticator app", "验证器应用")
      }
    >
      <button
        className="border"
        disabled={
          result?.value?.available !== true || typeof enabled !== "boolean"
        }
        onClick={() => show(true)}
      >
        {enabled ? t("Manage", "管理") : t("Set up", "设置")}
      </button>
      {open && (
        <Popup
          title={t("Account security", "账号安全")}
          busy={busy}
          close={close}
        >
          <form
            onSubmit={async (e) => {
              e.preventDefault();
              if (busy) return;
              const fields = new FormData(e.currentTarget);
              e.currentTarget.reset();
              wait(true);
              try {
                const body = pair
                  ? {
                      action: "verify",
                      challengeId: pair.id,
                      code: text(fields.get("code")),
                    }
                  : enabled
                    ? {
                        action: "disable",
                        password: text(fields.get("password")),
                        code: text(fields.get("code")),
                      }
                    : {
                        action: "enroll",
                        password: text(fields.get("password")),
                      };
                if (pair) recovery(null);
                const data = await request("auth/factor", user, body);
                if (!enabled && !pair) {
                  const uri = new URL(text(data.provisioningUri));
                  if (uri.protocol !== "otpauth:" || uri.host !== "totp")
                    throw Error();
                  set({
                    id: text(data.challengeId),
                    secret: text(uri.searchParams.get("secret")),
                  });
                } else if (data.state === "loginRequired") {
                  if (enabled) expire();
                  else if (
                    Array.isArray(data.recoveryCodes) &&
                    data.recoveryCodes.length === 8
                  ) {
                    recovery(data.recoveryCodes.map(text));
                    expire();
                  } else throw Error();
                } else throw Error();
              } catch {
                if (pair) {
                  recovery(undefined);
                  toast(
                    t(
                      "Verification failed. Check account security before retrying.",
                      "验证未完成，请查看账号安全状态后重试。",
                    ),
                  );
                } else fail(true);
              } finally {
                wait(false);
              }
            }}
          >
            <p>
              {t(
                "Changing this setting signs out all devices.",
                "修改此设置会注销所有设备。",
              )}
            </p>
            {pair ? (
              <pre className="terminal">{pair.secret}</pre>
            ) : (
              <label>
                {t("Current password", "当前密码")}
                <input
                  className="field"
                  name="password"
                  type="password"
                  autoComplete="current-password"
                  required
                />
              </label>
            )}
            {(pair || enabled === true) && (
              <label>
                {t("Verification code", "验证码")}
                <input
                  className="field"
                  name="code"
                  autoComplete="one-time-code"
                  required
                />
              </label>
            )}
            {failed && (
              <p role="alert">
                {t(
                  "Check your credentials and try again.",
                  "请核对身份信息后重试。",
                )}
              </p>
            )}
            <div className="actions">
              <button className="primary" disabled={busy}>
                {enabled
                  ? t("Disable two-factor authentication", "停用双因素验证")
                  : t("Continue", "继续")}
              </button>
            </div>
          </form>
        </Popup>
      )}
    </Pref>
  );
}
function DisplayPreference() {
  const { t } = useStudio(),
    { value } = useLook();
  const [expanded, toggle] = useState(false),
    [copy, show] = useState(false);
  const mode = value.thinking,
    open = mode === "fixed" ? !expanded : expanded;
  const status = mode === "status";
  const agent = providers.find((k) => k === value.preferred?.agent);
  const content = t(
    "Thinking content appears here when the agent reports it.",
    "当 Agent 提供思考正文时，内容会显示在这里。",
  );
  const hint =
    mode === "fixed"
      ? t("Follow new lines, scroll up to pause.", "多行实时更新，上滑可回看。")
      : status
        ? t(
            "Show status until thinking ends.",
            "只在回复中提示状态，结束后消失。",
          )
        : t(
            "Preview the latest line and click to expand.",
            "最新一行随回复滚动，点按可展开。",
          );
  useEffect(() => toggle(false), [mode]);
  const heading = (
    <>
      <i className="signal" />
      <span className="flowState">{t("Thinking", "思考中")}</span>
    </>
  );
  return (
    <>
      <h3>{t("Thinking display", "思考显示")}</h3>
      <p className="info">
        {t(
          "Thinking follows the current answer. This does not change reasoning effort.",
          "思考跟随当前回复。切换显示方式不改变模型思考强度。",
        )}
      </p>
      <div className="designPanel">
        <ThinkingChoices />
        <div className="previewWell">
          <div className="row agent">
            <Glyph provider={agent ?? "codex"} />
            <b>{agent ? agentNames[agent] : "Agent"}</b>
            <small>
              {value.preferred?.id} &nbsp;·&nbsp;{" "}
              {t("Style preview", "样式预览")}
            </small>
          </div>
          <div id="previewStream">
            <div className="row flowHead">
              {status ? (
                <div className="row flowStatus">{heading}</div>
              ) : (
                <button
                  className="peek"
                  aria-expanded={open}
                  onClick={() => toggle(!expanded)}
                >
                  {heading}
                  {open ? down : more}
                  {!open && <span className="latestFragment">{content}</span>}
                </button>
              )}
              {spacer}
            </div>
            {!status && open && (
              <div className="flowBody" tabIndex={0}>
                {content}
              </div>
            )}
          </div>
        </div>
        <div className="between small mute cluster">
          <span>{hint}</span>
          <button className="border" onClick={() => show(!copy)}>
            <Icon name="spark" />
            {t("Thinking display details", "查看思考显示说明")}
          </button>
        </div>
        {copy && (
          <p className="info">
            {t(
              "Only private live signals are displayed. They are not written to drafts.",
              "仅显示当前会话可见的实时信号，思考正文不写入草稿。",
            )}
          </p>
        )}
      </div>
    </>
  );
}
