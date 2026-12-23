import { useEffect, useRef, useState } from "react";
import type { Copy } from "./Access";
import { displayName } from "./administration";
import type { Library } from "./sessions";
import { Folder } from "./RegisterProject";

export function Projects({
  projects,
  t,
  add,
  searching,
  search,
  refresh,
}: {
  projects: Library["projects"];
  t: Copy;
  add: () => void;
  searching: boolean;
  search: (active: boolean) => void;
  refresh: () => void;
}) {
  const [query, setQuery] = useState("");
  const term = useRef<HTMLInputElement>(null);
  const searchButton = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (searching) term.current?.focus();
    else setQuery("");
  }, [searching]);
  const matches = projects.filter((p) =>
    p.name.toLowerCase().includes(query.trim().toLowerCase()),
  );
  const empty = !projects.length && !searching;
  function cancel() {
    search(false);
    searchButton.current?.focus();
  }
  return (
    <section
      className={empty ? "empty-projects" : "project-list"}
      onKeyDown={(event) => {
        if (
          searching &&
          event.key === "Escape" &&
          !event.nativeEvent.isComposing
        )
          cancel();
      }}
    >
      {empty && <Folder />}
      <h2>
        {empty
          ? t("Start with a project", "从一个项目开始")
          : t("Projects", "项目")}
      </h2>
      {empty && (
        <p>
          {t(
            "Choose an existing directory on the service host for your first private session.",
            "选择服务主机上的已有目录，就能开始第一段私有会话。",
          )}
        </p>
      )}
      <div className="actions">
        <button className="primary" data-add-project onClick={add}>
          <span aria-hidden="true">＋ </span>
          {t("Add existing project", "添加已有项目")}
        </button>
        <button
          ref={searchButton}
          onClick={() => (searching ? cancel() : search(true))}
        >
          {searching
            ? t("Cancel search", "取消查找")
            : t("Find shared projects", "查找共享项目")}
        </button>
      </div>
      {searching && (
        <>
          <label>
            {t("Search authorized projects", "搜索获准项目")}
            <input
              type="search"
              autoComplete="off"
              ref={term}
              value={query}
              onChange={(e) => setQuery(e.target.value)}
            />
          </label>
          {!matches.length && (
            <p role="status">
              {t(
                "No matching projects. Ask the owner for access or add a project as an administrator.",
                "无匹配项目。请联系所有者授权，或以管理员身份添加项目。",
              )}
            </p>
          )}
          <button onClick={refresh}>{t("Check access", "核对权限")}</button>
        </>
      )}
      <div className="rows">
        {matches.map((project) => (
          <a key={project.id} href={"#project/" + project.id}>
            <bdi>
              {displayName(project.name)} · {project.id.slice(0, 10)}
            </bdi>
            <small>
              {t("Default workspace", "默认工作区")} · {project.workspaceId}
            </small>
          </a>
        ))}
      </div>
    </section>
  );
}
