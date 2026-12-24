import {
  useEffectEvent,
  useEffect,
  useRef,
  useState,
  type FormEvent,
} from "react";
import type { Copy } from "./Access";
import { current, Failure, IdentityChanged, type Identity } from "./api";
import {
  apply,
  displayName,
  load,
  roles,
  scopes,
  type View,
  type Plan,
  type Query,
} from "./administration";
import { localTime } from "./locale";
import { authorize } from "./settings";

type Directory = Extract<View, { area: "accounts" }>;
type Account = Directory["items"][number];
type Scope = (typeof scopes)[number];
type Review = (plan: Plan) => void;

function scopeLabel(scope: Scope, t: Copy) {
  return {
    view: t("Read only", "只读"),
    execute: t("Execute", "执行"),
    gitWrite: t("Write Git", "写入 Git"),
    executeAndGitWrite: t("Execute and write Git", "执行和写入 Git"),
  }[scope];
}
function roleLabel(role: Account["role"], t: Copy) {
  return {
    Admin: t("Administrator", "管理员"),
    Member: t("Member", "成员"),
    Viewer: t("Viewer", "观察者"),
  }[role];
}

function ProjectSelect({
  t,
  view,
  select,
}: {
  t: Copy;
  view: Directory;
  select: (id: string) => void;
}) {
  return (
    <label>
      {t("Project", "项目")}
      <select
        value={view.project?.id ?? ""}
        onChange={(e) => select(e.target.value)}
      >
        <option value="">
          {t("Choose an owned project", "选择自己创建的项目")}
        </option>
        {view.projects.map((p) => (
          <option key={p.id} value={p.id}>
            {p.name} · {p.id}
          </option>
        ))}
      </select>
    </label>
  );
}

function AccountEditor({
  members,
  view,
  account,
  t,
  review,
  select,
  devices,
}: {
  members: boolean;
  view: Directory;
  account: Account;
  t: Copy;
  review: Review;
  select: (project: string) => void;
  devices: () => void;
}) {
  const granted = view.grants.get(account.id);
  const [scope, setScope] = useState<Scope>(granted ?? "view");
  const [role, setRole] = useState(account.role);
  function membership(next: Scope | null) {
    if (view.project && view.acl !== null)
      review({
        action: "membership",
        account,
        project: view.project.id,
        name: view.project.name,
        revision: view.acl,
        scope: next,
      });
  }
  return (
    <>
      <p>
        <bdi>{account.name}</bdi> · {roleLabel(account.role, t)} ·{" "}
        <code>{account.id}</code>
      </p>
      {!members && (
        <>
          <button onClick={devices}>{t("Account devices", "账号设备")}</button>
          {account.disabled ? (
            <p>{t("Disabled", "已停用")}</p>
          ) : (
            <>
              <label>
                {t("Account role", "账号角色")}
                <select
                  value={role}
                  onChange={(e) =>
                    setRole(
                      roles.find((r) => r === e.target.value) ?? account.role,
                    )
                  }
                >
                  {roles.map((r) => (
                    <option key={r} value={r}>
                      {roleLabel(r, t)}
                    </option>
                  ))}
                </select>
              </label>
              <button
                disabled={role === account.role}
                onClick={() => review({ action: "role", account, role })}
              >
                {t("Change role", "更改角色")}
              </button>
              <button onClick={() => review({ action: "disable", account })}>
                {t("Disable account", "停用账号")}
              </button>
            </>
          )}
        </>
      )}
      {!members && <ProjectSelect t={t} view={view} select={select} />}
      {view.project && (
        <>
          <p>
            {t("Current access", "当前授权")} ·{" "}
            {granted
              ? scopeLabel(granted, t)
              : t("No explicit grant", "无显式授权")}
          </p>
          {account.role === "Viewer" && (
            <p>
              {t(
                "A viewer can only read, even with an execution grant.",
                "观察者即使获得执行授权也只能读取。",
              )}
            </p>
          )}
          {!account.disabled && (
            <>
              <label>
                {t("Project access", "项目授权")}
                <select
                  value={scope}
                  onChange={(e) =>
                    setScope(scopes.find((s) => s === e.target.value) ?? "view")
                  }
                >
                  {scopes.map((s) => (
                    <option value={s} key={s}>
                      {scopeLabel(s, t)}
                    </option>
                  ))}
                </select>
              </label>
              <button
                disabled={granted === scope}
                onClick={() => membership(scope)}
              >
                {t("Apply access", "应用授权")}
              </button>
            </>
          )}
          {granted && (
            <button onClick={() => membership(null)}>
              {t("Remove access", "移除权限")}
            </button>
          )}
        </>
      )}
    </>
  );
}

function Impact({ plan, t }: { plan: Plan; t: Copy }) {
  if (plan.action === "revokeDevice")
    return (
      <>
        <p>
          {t("Revoke login", "撤销登录")} ·{" "}
          <bdi>{plan.owner?.name ?? t("My devices", "我的设备")}</bdi> ·{" "}
          {plan.device.kind}
        </p>
        <p>
          {t("Device", "设备")} · {plan.device.device}
        </p>
        <p>
          {t("Login", "登录")} · {plan.device.id}
        </p>
        <p>
          {plan.device.current
            ? t("This signs you out here.", "这会退出本设备的登录。")
            : t(
                "This ends the selected login and its subscriptions.",
                "将结束所选登录及其订阅。",
              )}
        </p>
      </>
    );
  const account = plan.account;
  return (
    <>
      <p>
        <bdi>{account.name}</bdi> · {account.id}
      </p>
      {plan.action === "membership" ? (
        <>
          <p>
            <bdi>{plan.name}</bdi> · {plan.project}
          </p>
          <strong>
            {plan.scope
              ? scopeLabel(plan.scope, t)
              : t("Remove access", "移除权限")}
          </strong>
          <p>
            {plan.scope
              ? t(
                  "This replaces the current grant. Reducing access can invalidate active sessions and pending work.",
                  "这会替换当前授权。降低权限可能使会话和待处理任务失效。",
                )
              : t(
                  "Removal ends active subscriptions and access to project sessions. Delivered content cannot be recalled.",
                  "移除后会终止活动订阅和项目会话访问，已交付的内容无法收回。",
                )}
          </p>
        </>
      ) : (
        <>
          <strong>
            {plan.action === "role"
              ? roleLabel(account.role, t) + " → " + roleLabel(plan.role, t)
              : t("Disable account", "停用账号")}
          </strong>
          <p>
            {t(
              "All devices for this account will be signed out. Access to shared sessions may be lost.",
              "此账号的所有设备都将退出，可能失去共享会话访问权。",
            )}
          </p>
        </>
      )}
    </>
  );
}

type Props = { user: Identity; t: Copy; expired: () => void };
export function AdministrationPanel({ user, t, expired }: Props) {
  const modal = useRef<HTMLDialogElement>(null),
    heading = useRef<HTMLHeadingElement>(null);
  const task = useRef<AbortController | null>(null),
    composing = useRef(false);
  const [members, showMembers] = useState(false);
  const [visible, show] = useState(false);
  const [view, setView] = useState<View>();
  const [selected, choose] = useState("");
  const [plan, review] = useState<Plan>();
  const [query, setQuery] = useState<Query>({ area: "accounts" });
  const [cursor, setCursor] = useState<string | null>(null);
  const [status, setStatus] = useState<
    "loading" | "saved" | "failed" | "unknown" | "conflict" | "credentials" | ""
  >("");
  const busy = status === "loading";
  const title = t("Administration", "管理");
  const account =
    view?.area === "accounts"
      ? view.items.find((a) => a.id === selected)
      : undefined;
  function focus() {
    requestAnimationFrame(() => heading.current?.focus());
  }
  function clear() {
    task.current?.abort();
    task.current = null;
    composing.current = false;
    setView(undefined);
    showMembers(false);
    review(undefined);
    choose("");
    setQuery({ area: "accounts" });
    setCursor(null);
  }
  const invalidate = useEffectEvent(expired);
  useEffect(() => () => task.current?.abort(), []);
  useEffect(() => {
    if (!visible || busy) return;
    let live = true;
    let timer = 0;
    async function check() {
      try {
        await current(user);
      } catch (error) {
        if (!live) return;
        clear();
        if (
          error instanceof IdentityChanged ||
          (error instanceof Failure && error.status === 401)
        )
          invalidate();
        else setStatus("failed");
        return;
      }
      if (live) timer = window.setTimeout(check, 2000);
    }
    timer = window.setTimeout(check, 2000);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [visible, busy, user]);

  async function run(
    target: Query,
    after: string | null = null,
    edit?: { plan: Plan; credentials: FormData },
  ) {
    if (task.current) return;
    const controller = new AbortController(),
      signal = controller.signal;
    task.current = controller;
    setStatus("loading");
    review(undefined);
    setView(undefined);
    setQuery(target);
    setCursor(after);
    let stage: "read" | "proof" | "writing" | "saved" = "read";
    try {
      if (edit) {
        const { plan, credentials } = edit;
        stage = "proof";
        const token =
          plan.action === "membership"
            ? null
            : await authorize(user, credentials, signal, plan.action);
        signal.throwIfAborted();
        stage = "writing";
        await apply(user, plan, token, signal);
        stage = "saved";
      }
      const next = await load(user, target, after, signal);
      if (signal.aborted) return;
      setView(next);
      if (!next.admin) showMembers(false);
      setStatus(edit ? "saved" : "");
    } catch (error) {
      if (signal.aborted) return;
      const code = error instanceof Failure ? error.status : 0;
      if (
        error instanceof IdentityChanged ||
        ((code === 401 || code === 403) &&
          !(await current(user).catch(() => null)))
      ) {
        if (!signal.aborted) expired();
        return;
      }
      if (signal.aborted) return;
      choose("");
      setQuery({ area: "accounts" });
      setCursor(null);
      setStatus(
        code === 409
          ? "conflict"
          : stage === "saved" ||
              (stage === "writing" && (code === 0 || code >= 500))
            ? "unknown"
            : stage === "proof"
              ? "credentials"
              : "failed",
      );
    } finally {
      if (task.current === controller) {
        task.current = null;
        focus();
      }
    }
  }
  function confirm(e: FormEvent<HTMLFormElement>) {
    e.preventDefault();
    if (!plan || composing.current || task.current) return;
    const credentials = new FormData(e.currentTarget);
    e.currentTarget.reset();
    void run(query, cursor, { plan, credentials });
  }
  const start = () => {
    showMembers(false);
    choose("");
    void run({ area: "accounts" });
  };
  const prepare: Review = (next) => {
    review(next);
    setStatus("");
    focus();
  };
  return (
    <>
      <button
        id="site-admin"
        onClick={() => {
          modal.current?.showModal();
          show(true);
          start();
        }}
      >
        {title}
      </button>
      <dialog
        className="policy administration"
        aria-labelledby="management-title"
        ref={modal}
        onCancel={(e) => {
          if (busy) e.preventDefault();
        }}
        onClose={() => {
          clear();
          show(false);
          setStatus("");
        }}
        onCompositionStart={() => {
          composing.current = true;
        }}
        onCompositionEnd={() => {
          composing.current = false;
        }}
        onBlur={() => {
          composing.current = false;
        }}
      >
        <h2 id="management-title" tabIndex={-1} ref={heading}>
          {plan ? t("Review impact", "复核影响") : title}
        </h2>
        <p>
          <bdi>{displayName(user.username)}</bdi> · {location.host} ·{" "}
          {user.serverId}
        </p>
        <p>
          {t(
            "A shared host requires mutual trust. Files, processes and native accounts are not isolated.",
            "共享主机要求使用者相互信任。文件、进程和原生账号没有用户级隔离。",
          )}
        </p>
        {busy && <p role="status">{t("Loading…", "正在加载…")}</p>}
        {status === "saved" && (
          <p role="status">{t("Change saved", "变更已保存")}</p>
        )}
        {!busy && !view && (
          <>
            <p role="alert">
              {status === "conflict"
                ? t(
                    "The version changed. Reload and review again.",
                    "版本已变化，请重新读取并复核。",
                  )
                : status === "credentials"
                  ? t(
                      "Verification failed. Check your credentials.",
                      "验证失败，请核对凭据。",
                    )
                  : status === "unknown"
                    ? t(
                        "Check the latest state and audit before any further change.",
                        "结果待核实。请先查看最新状态和审计记录。",
                      )
                    : t(
                        "Unable to load or change this resource. Check your permissions and connection.",
                        "无法读取或更改此资源。请检查权限及连接。",
                      )}
            </p>
            <button onClick={start}>
              {t("Reload directory", "重新读取目录")}
            </button>
          </>
        )}
        {plan ? (
          <form
            onSubmit={confirm}
            onKeyDown={(e) => {
              // Only the explicit confirmation button can submit a sensitive form.
              if (e.key === "Enter" && e.target instanceof HTMLInputElement)
                e.preventDefault();
            }}
          >
            <Impact plan={plan} t={t} />
            {plan.action !== "membership" && (
              <>
                <label>
                  {t("Current password", "当前密码")}
                  <input
                    type="password"
                    name="password"
                    required
                    maxLength={512}
                    autoComplete="current-password"
                  />
                </label>
                <label>
                  {t(
                    "If enabled, enter a verification or recovery code",
                    "已启用双因素时请输入验证码或恢复码",
                  )}
                  <input
                    type="password"
                    name="factor"
                    maxLength={128}
                    autoComplete="one-time-code"
                  />
                </label>
              </>
            )}
            <button
              type="button"
              onClick={() => {
                review(undefined);
                focus();
              }}
            >
              {t("Cancel", "取消")}
            </button>
            <button className="primary">
              {t("Confirm change", "确认更改")}
            </button>
          </form>
        ) : (
          view && (
            <>
              {view.admin && (
                <>
                  <button
                    onClick={() => void run({ area: "devices", owner: null })}
                  >
                    {t("My devices", "我的设备")}
                  </button>
                  <button
                    onClick={() => {
                      choose("");
                      showMembers(true);
                      void run({ area: "accounts" });
                    }}
                  >
                    {t("Project members", "项目成员")}
                  </button>
                  <button onClick={start}>{t("Accounts", "账号列表")}</button>
                  <button onClick={() => void run({ area: "audit" })}>
                    {t("Audit", "审计")}
                  </button>
                </>
              )}
              {view.area === "accounts" && (
                <>
                  {members && (
                    <>
                      <h3>{t("Project members", "项目成员")}</h3>
                      <ProjectSelect
                        t={t}
                        view={view}
                        select={(project) => {
                          choose("");
                          void run({ area: "accounts", project });
                        }}
                      />
                      {view.project && (
                        <>
                          <p>
                            {t("Explicit grants", "已授权账号")} ·{" "}
                            {view.grants.size} · {t("ACL revision", "授权版本")}{" "}
                            {view.acl}
                          </p>
                          <ul>
                            {view.items.map((a) => {
                              const scope = view.grants.get(a.id);
                              return (
                                scope && (
                                  <li key={a.id}>
                                    <button
                                      aria-pressed={selected === a.id}
                                      onClick={() => choose(a.id)}
                                    >
                                      <bdi>{a.name}</bdi> ·{" "}
                                      {scopeLabel(scope, t)} · {a.id}
                                    </button>
                                  </li>
                                )
                              );
                            })}
                          </ul>
                          {(view.next || cursor) && (
                            <p>
                              {t(
                                "Showing grants on this account page.",
                                "仅列出本页账号的授权。",
                              )}
                            </p>
                          )}
                        </>
                      )}
                    </>
                  )}
                  {(!members || view.project) && (
                    <label>
                      {members
                        ? t("Manage access for", "管理以下账号的权限")
                        : t("Account", "账号")}
                      <select
                        value={account?.id ?? ""}
                        onChange={(e) => {
                          choose(e.target.value);
                          setStatus("");
                        }}
                      >
                        <option value="">
                          {t("Select account", "选择账号")}
                        </option>
                        {view.items.map((a) => (
                          <option key={a.id} value={a.id}>
                            {a.name} · {a.id}
                          </option>
                        ))}
                      </select>
                    </label>
                  )}
                  {account && (
                    <AccountEditor
                      members={members}
                      key={JSON.stringify([account.id, view.acl, members])}
                      view={view}
                      account={account}
                      t={t}
                      review={prepare}
                      select={(project) =>
                        void run({ area: "accounts", project }, cursor)
                      }
                      devices={() =>
                        void run({ area: "devices", owner: account })
                      }
                    />
                  )}
                </>
              )}
              {view.area === "devices" && (
                <>
                  <h3>
                    {t("Devices", "设备")} ·{" "}
                    <bdi>{view.owner?.name ?? displayName(user.username)}</bdi>
                  </h3>
                  <ul>
                    {view.items.map((d) => (
                      <li key={d.id}>
                        <strong>{d.kind}</strong>{" "}
                        {d.current && (
                          <span>{t("Current device", "当前设备")}</span>
                        )}
                        <div>
                          {t("Device", "设备")} · {d.device}
                        </div>
                        <div>
                          {t("Login", "登录")} · {d.id}
                        </div>
                        <div>
                          {localTime(d.created, t)} – {localTime(d.expires, t)}
                        </div>
                        <button
                          onClick={() =>
                            prepare({
                              action: "revokeDevice",
                              owner: view.owner,
                              device: d,
                            })
                          }
                        >
                          {t("Revoke login", "撤销登录")}
                        </button>
                      </li>
                    ))}
                  </ul>
                </>
              )}
              {view.area === "audit" && (
                <ul>
                  {view.items.map((e) => (
                    <li key={e.id}>
                      <strong>{e.action}</strong> · {e.decision} · {e.reason}
                      <div>
                        {localTime(e.at, t)} · {t("Actor", "发起人")} ·{" "}
                        {e.actor ?? "—"}
                      </div>
                      {e.device && (
                        <div>
                          {t("Device", "设备")} · {e.device}
                        </div>
                      )}
                      {e.login && (
                        <div>
                          {t("Login", "登录")} · {e.login}
                        </div>
                      )}
                      {e.target && (
                        <div>
                          {t("Target", "目标")} · {e.target}
                        </div>
                      )}
                      {e.project && (
                        <div>
                          {t("Project", "项目")} · {e.project}
                        </div>
                      )}
                      <small>
                        {t("Request", "请求")} · {e.request}
                      </small>
                    </li>
                  ))}
                </ul>
              )}
              {!view.items.length && <p>{t("No entries", "暂无记录")}</p>}
              {view.next && (
                <button
                  onClick={() => {
                    choose("");
                    void run(
                      view.area === "devices"
                        ? { area: "devices", owner: view.owner }
                        : query,
                      view.next,
                    );
                  }}
                >
                  {t("Next page", "下一页")}
                </button>
              )}
            </>
          )
        )}
        <button disabled={busy} onClick={() => modal.current?.close()}>
          {t("Close administration", "关闭管理")}
        </button>
      </dialog>
    </>
  );
}
