import { useEffect, useRef, useState } from "react";
import type { Copy } from "./Access";
import { Failure, IdentityChanged, type Identity } from "./api";
import { browse, type Directory } from "./native";
import { registerProject } from "./sessions";

export function Folder() {
  return (
    <span aria-hidden="true" className="mark">
      <svg
        viewBox="0 0 24 24"
        width="26"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.7"
        strokeLinejoin="round"
      >
        <path d="M2 6h8l2 2h10v12H2zM2 11h20" />
      </svg>
    </span>
  );
}

export function RegisterProject({
  user,
  t,
  cancel,
  registered,
  unavailable,
  denied,
}: {
  user: Identity;
  t: Copy;
  cancel: () => void;
  unavailable: (value: boolean) => void;
  registered: (view: Awaited<ReturnType<typeof registerProject>>) => void;
  denied: (error: unknown) => void;
}) {
  const [name, setName] = useState("");
  const [custom, setCustom] = useState(false);
  const [path, setPath] = useState("");
  const [directory, setDirectory] = useState<Directory>();
  const [host, setHost] = useState("");
  const [busy, setBusy] = useState(true);
  const [problem, setProblem] = useState<
    "directory" | "admin" | "conflict" | "offline"
  >();
  const active = useRef<AbortController>(null);
  const errorPanel = useRef<HTMLDivElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const paths = useRef<HTMLDivElement>(null);
  async function check(next: string, save = false) {
    active.current?.abort();
    const controller = new AbortController();
    active.current = controller;
    setBusy(true);
    setProblem(undefined);
    try {
      if (save) {
        const result = await registerProject(user, name.trim(), next);
        if (!controller.signal.aborted) registered(result);
      } else {
        const current = await browse(user, next, controller.signal);
        if (controller.signal.aborted) return;
        setHost(current.host);
        setDirectory(current);
        setPath(current.path);
        if (!custom && current.path)
          setName(current.path.split("/").at(-1) ?? "");
      }
    } catch (error) {
      if (controller.signal.aborted) return;
      if (
        error instanceof IdentityChanged ||
        (error instanceof Failure && error.status === 401)
      ) {
        denied(error);
        return;
      }
      setDirectory(undefined);
      setPath("");
      const status = error instanceof Failure ? error.status : 0;
      if ([400, 403, 404, 409].includes(status)) {
        setProblem(
          status === 409
            ? "conflict"
            : !next && status === 403
              ? "admin"
              : "directory",
        );
      } else if (save) denied(error);
      else setProblem("offline");
    } finally {
      if (!controller.signal.aborted) setBusy(false);
    }
  }
  useEffect(() => {
    void check("");
    return () => active.current?.abort();
  }, [user.deviceId]);
  useEffect(() => {
    if (busy) return;
    if (problem) errorPanel.current?.focus();
    else if (directory?.path) paths.current?.focus();
    else heading.current?.focus();
  }, [busy, problem, directory]);
  useEffect(() => {
    unavailable(problem === "directory");
    return () => unavailable(false);
  }, [problem, unavailable]);
  const valid = directory?.path === path && !!path;
  return (
    <section
      className="setup"
      onKeyDown={(event) => {
        if (!busy && event.key === "Escape" && !event.nativeEvent.isComposing)
          cancel();
      }}
    >
      <Folder />
      <h2 ref={heading} tabIndex={-1}>
        {t("Register project", "登记项目")}
      </h2>
      <p>
        {t(
          "Choose a host directory. No files are read from this device.",
          "只会登记服务主机上的已有目录，不会读取此设备的文件。",
        )}
      </p>
      <div className="caption">
        {t("Service · Execution host", "服务 · 执行主机")}
      </div>
      <div className="line">
        {location.host}{" "}
        {host && (
          <>
            {" "}
            · <bdi>{host}</bdi>
          </>
        )}
      </div>
      <fieldset disabled={busy}>
        {problem !== "admin" && (
          <label>
            {t("Project name", "项目名称")}
            <input
              autoComplete="off"
              maxLength={256}
              value={name}
              onChange={(e) => {
                setCustom(!!e.target.value);
                setName(e.target.value);
              }}
            />
          </label>
        )}
        {problem ? (
          <div role="alert" tabIndex={-1} ref={errorPanel} className="notice">
            {problem === "admin"
              ? t(
                  "Only administrators can register a directory. Return to find a shared project.",
                  "只有管理员可以登记目录。请返回查找共享项目。",
                )
              : problem === "conflict"
                ? t(
                    "Project not registered. Check for an existing project or a conflicting name.",
                    "未登记项目，请核对已有项目或名称冲突。",
                  )
                : problem === "offline"
                  ? t(
                      "Could not check this host. Verify the service connection and try again.",
                      "无法检查主机。请核对服务连接后重试。",
                    )
                  : t(
                      "Project not registered. Choose an available directory under the allowed root.",
                      "未登记项目。请在主机允许的范围内重新选择可用目录。",
                    )}
            {problem !== "admin" && (
              <details>
                <summary>
                  {t("Host configuration guidance", "查看主机配置指引")}
                </summary>
                {t(
                  "Ask the host administrator which project root is configured. Choose an existing subdirectory there. Use a relative path without links or parent steps.",
                  "请向主机管理员核对允许的项目根目录。在该目录下选择已有子目录，使用不含链接或上级跳转的相对路径。",
                )}
              </details>
            )}
          </div>
        ) : (
          <>
            <div className="path-entry">
              <label>
                {t("Relative directory", "相对目录")}
                <input
                  value={path}
                  autoComplete="off"
                  placeholder={t("Allowed root", "允许的根目录")}
                  spellCheck={false}
                  maxLength={4096}
                  onChange={(e) => setPath(e.target.value)}
                />
              </label>
              <button onClick={() => void check(path)}>
                {t("Check directory", "检查目录")}
              </button>
            </div>
            {directory && (
              <div tabIndex={-1} ref={paths}>
                <div className="rows directories">
                  {directory.path && (
                    <button
                      onClick={() =>
                        void check(
                          directory.path.split("/").slice(0, -1).join("/"),
                        )
                      }
                    >
                      ↑ {t("Parent directory", "上级目录")}
                    </button>
                  )}
                  {directory.directories.map((child) => (
                    <button
                      key={child}
                      onClick={() =>
                        void check(
                          [directory.path, child].filter(Boolean).join("/"),
                        )
                      }
                    >
                      <bdi>{child}</bdi>
                      <span aria-hidden="true">›</span>
                    </button>
                  ))}
                </div>
                {directory.directories.length === 200 && (
                  <small>
                    {t(
                      "Showing the first 200. Enter a relative directory to check another path.",
                      "仅显示前 200 项，其他目录可输入相对路径检查。",
                    )}
                  </small>
                )}
                {valid ? (
                  <div className="notice">
                    {directory.git
                      ? t("Git repository", "Git 仓库")
                      : t("Plain directory", "普通目录")}{" "}
                    · <code>{path}</code>
                    <br />
                    <small>
                      {t(
                        "Access includes this directory and its children for authorized members only.",
                        "范围包含该目录与子目录。只有获准成员可以访问。",
                      )}
                    </small>
                  </div>
                ) : (
                  <p>
                    {t(
                      "Choose a subdirectory or enter its relative path and check it.",
                      "请选择子目录，或输入相对路径后检查。",
                    )}
                  </p>
                )}
              </div>
            )}
          </>
        )}
        {busy && (
          <p role="status">{t("Checking with the host…", "正在与主机核对…")}</p>
        )}
        <div className="foot">
          <button onClick={cancel}>{t("Cancel", "取消")}</button>
          {problem ? (
            problem !== "admin" && (
              <button className="primary" onClick={() => void check("")}>
                {t("Choose again", "重新选择")}
              </button>
            )
          ) : (
            <button
              className="primary"
              disabled={
                !valid || !name.trim() || Array.from(name.trim()).length > 128
              }
              onClick={() => void check(path, true)}
            >
              {t("Confirm registration", "确认登记")}
            </button>
          )}
        </div>
      </fieldset>
    </section>
  );
}
