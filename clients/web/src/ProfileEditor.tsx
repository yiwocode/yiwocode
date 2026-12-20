import { useState } from "react";
import type { Copy } from "./Access";
import type { Catalog, Change } from "./profiles";

type Props = {
  t: Copy;
  options: Catalog;
  reload: (change?: Change) => void;
  action: "saved" | "probed" | undefined;
};

function guidance(code: string | null, t: Copy) {
  switch (code) {
    case "verifyExecutableOnHost":
      return t(
        "Check the installation on the host.",
        "请检查主机上的程序安装。",
      );
    case "signInOnHost":
      return t(
        "Sign in on the host with the service account.",
        "请用服务运行账号在主机上登录。",
      );
    case "verifyLoginOnHost":
      return t(
        "Verify the native login on the host.",
        "请在主机上核对原生登录。",
      );
    case "configureModelOnHost":
      return t("Configure a model on the host.", "请在主机上配置模型。");
    case "checkVersionOnHost":
      return t("Check the installed version.", "请检查主机上的程序版本。");
    case "retryProbeOnHost":
      return t("Probe timed out. Check the host.", "探测超时，请检查主机。");
    default:
      return code
        ? t("Ask the host administrator.", "请联系主机管理员。")
        : null;
  }
}

export function Profiles({ t, options, reload, action }: Props) {
  const [alias, select] = useState("");
  const [modified, mark] = useState<Catalog>();
  const managed = options.profiles.filter((p) => p.edit);
  const edit = managed.find((p) => p.id === alias)?.edit;
  if (!options.diagnostics) return null;
  return (
    <details className="parameters" open={action ? true : undefined}>
      <summary data-after-save={action}>
        {t("Manage profiles", "管理配置")}
      </summary>
      <p>
        {t(
          "Saved defaults apply to new sessions. Open sessions keep their launch settings.",
          "保存的默认值用于新会话，已有会话保留启动设置。",
        )}
      </p>
      <div className="profile-grid">
        <div onChange={() => mark(options)}>
          <label>
            {t("Edit profile", "编辑配置")}
            <select
              value={edit ? alias : ""}
              onChange={(e) => select(e.target.value)}
            >
              <option value="">
                {t("New Mock profile", "新建 Mock 配置")}
              </option>
              {managed.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.id} · {p.name}
                </option>
              ))}
            </select>
          </label>
          <Editor
            key={alias + "-" + (edit?.editRevision ?? 0) + "-" + managed.length}
            t={t}
            reload={reload}
            initial={edit ? { ...edit, alias } : null}
          />
          {action === "probed" && modified !== options && (
            <p role="status">{t("Probe complete", "已完成探测")}</p>
          )}
          {action === "saved" && modified !== options && (
            <p role="status">{t("Profile saved", "已保存配置")}</p>
          )}
        </div>
        <div className="diagnostics">
          <button onClick={() => reload()}>
            {t("Probe profiles", "探测配置")}
          </button>
          <p>
            {t(
              "Offline samples only. Account and quota are simulated. Tools and sandbox permissions are fixed.",
              "仅使用离线样本。账号和额度为模拟数据，工具和沙箱权限不可更改。",
            )}
          </p>
          <ul aria-label={t("Offline diagnostics", "离线诊断")}>
            {options.diagnostics.map((d) => (
              <li key={d.id}>
                <strong>{d.id}</strong> ·{" "}
                {d.version ?? t("Version unknown", "版本未知")}
                <small>
                  {d.login === "notRequired"
                    ? t("No login required", "无需登录")
                    : d.login === "signedIn"
                      ? t("Signed in", "已登录")
                      : d.login === "signedOut"
                        ? t("Signed out", "未登录")
                        : t("Login unknown", "登录未知")}
                  {d.account && (
                    <>
                      {" "}
                      · {d.account} · {d.remaining}{" "}
                      {t("requests left", "次剩余请求")}
                    </>
                  )}
                  {d.model && !d.remedy && <> · {d.model}</>}
                </small>
                {guidance(d.remedy, t)}
              </li>
            ))}
          </ul>
        </div>
      </div>
    </details>
  );
}

function Editor({
  t,
  reload,
  initial,
}: Pick<Props, "t" | "reload"> & { initial: Change | null }) {
  const [suffix, setSuffix] = useState(initial?.alias.slice(5) ?? "");
  const [name, setName] = useState(initial?.name ?? "");
  const [model, setModel] = useState(initial?.model ?? "deterministic");
  const [environment, setEnvironment] = useState(
    initial?.environment ?? "standard",
  );
  const valid =
    /^[a-z0-9]{1,24}$/.test(suffix) && !!name.trim() && !/[\p{Cc}]/u.test(name);
  const restart =
    initial && (model !== initial.model || environment !== initial.environment);
  return (
    <>
      <label>
        {t("Profile suffix", "配置后缀")}
        <input
          disabled={!!initial}
          maxLength={24}
          value={suffix}
          onChange={(e) => setSuffix(e.target.value)}
          placeholder="example"
        />
      </label>
      <small>
        {t(
          "Use 1–24 lowercase letters or digits.",
          "请输入 1 至 24 个小写英文字母或数字。",
        )}{" "}
        <code>mock-{suffix}</code>
      </small>
      <label>
        {t("Display name", "显示名称")}
        <input
          value={name}
          maxLength={128}
          onChange={(e) => setName(e.target.value)}
        />
      </label>
      <label>
        {t("Default model", "默认模型")}
        <select value={model} onChange={(e) => setModel(e.target.value)}>
          <option>deterministic</option>
          <option>compact</option>
        </select>
      </label>
      <label>
        {t("Environment preset", "环境预设")}
        <select
          value={environment}
          onChange={(e) => setEnvironment(e.target.value)}
        >
          <option>standard</option>
          <option>alternate</option>
        </select>
      </label>
      {restart && (
        <p role="status">
          {t(
            "Launch settings changed. Start a new session to use them.",
            "启动设置已变化，请新建会话以使用新设置。",
          )}
        </p>
      )}
      <button
        className="primary"
        disabled={!valid}
        onClick={() =>
          reload({
            alias: "mock-" + suffix,
            name,
            model,
            environment,
            editRevision: initial?.editRevision ?? null,
          })
        }
      >
        {t("Save profile", "保存配置")}
      </button>
    </>
  );
}
