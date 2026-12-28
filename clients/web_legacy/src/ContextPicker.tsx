import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { Copy } from "./Access";
import { Failure, type Identity } from "./api";
import { printable } from "./Markdown";
import { Modal } from "./Navigator";
import { check } from "./sessions";
import {
  deviceBytes,
  addDevice,
  contextFiles,
  claudeSuggestions,
  limits,
  type Pick,
} from "./turnInputs";
import { sessionReview } from "./workspace";

type Match = { path: string; directory: boolean };
function selectable(path: string) {
  return !path.split("/").some((segment) => segment.toLowerCase() === ".git");
}
type Props = {
  projectOnly: boolean;
  recipient: string;
  claude?: boolean;
  t: Copy;
  user: Identity;
  sid: string;
  root: string;
  draft: string;
  items: Pick[];
  term: string;
  close: (items?: Pick[]) => void;
};

async function candidates(
  user: Identity,
  sid: string,
  term: string,
  signal: AbortSignal,
) {
  const at = term.lastIndexOf("/");
  const path = at === -1 ? "" : term.slice(0, at);
  const q = term.slice(at + 1);
  const files: Match[] = [];
  if (!selectable(path)) return [];
  let cursor: string | undefined;
  let remaining = 16;
  do {
    const { page } = await sessionReview(
      user,
      sid,
      { kind: "tree", path, ...(cursor && { cursor }) },
      signal,
    );
    check(page.kind === "tree");
    files.push(
      ...page.items.filter(
        (f) =>
          selectable(f.path) && f.name.toLowerCase().includes(q.toLowerCase()),
      ),
    );
    cursor = page.next ?? undefined;
  } while (cursor && --remaining && files.length < 50 && q);
  if (q && !files.length) {
    const result = await sessionReview(
      user,
      sid,
      { kind: "search", path, q },
      signal,
    ).catch(() => null);
    if (result?.page.kind === "search")
      for (const item of result.page.items)
        if (selectable(item.path) && !files.some((f) => f.path === item.path))
          files.push({ path: item.path, directory: false });
  }
  return files
    .sort(
      (a, b) => Number(b.path.endsWith(term)) - Number(a.path.endsWith(term)),
    )
    .slice(0, 50);
}

function DevicePreview({
  file,
  t,
}: {
  file: Extract<Pick, { key: string }>;
  t: Copy;
}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [failed, fail] = useState(false);
  useEffect(() => {
    const node = canvas.current;
    if (!node || !file[deviceBytes]) return;
    const bytes = Uint8Array.from(atob(file[deviceBytes]), (c) =>
      c.charCodeAt(0),
    );
    void createImageBitmap(new Blob([bytes], { type: "image/png" })).then(
      (image) => {
        if (node.isConnected) {
          const scale = Math.min(1, 360 / image.width, 200 / image.height);
          node.width = Math.max(1, Math.round(image.width * scale));
          node.height = Math.max(1, Math.round(image.height * scale));
          node
            .getContext("2d")
            ?.drawImage(image, 0, 0, node.width, node.height);
        }
        image.close();
      },
      () => fail(true),
    );
  }, [file]);
  if (!file[deviceBytes] || failed)
    return <p>{t("Preview unavailable", "无法预览")}</p>;
  if (file.mediaType === "image/png")
    return <canvas aria-label={file.name} ref={canvas} />;
  const text = new TextDecoder().decode(
    Uint8Array.from(atob(file[deviceBytes]), (c) => c.charCodeAt(0)),
  );
  return <pre>{printable(text)}</pre>;
}

export function ContextPicker({
  projectOnly,
  recipient,
  claude,
  t,
  user,
  sid,
  root,
  items,
  draft,
  term,
  close,
}: Props) {
  const [native, selectNative] = useState(false);
  const [picks, set] = useState(items);
  const [query, search] = useState(term);
  const [matches, show] = useState<Match[]>();
  const [index, select] = useState(0);
  const [error, warn] = useState("");
  const [preview, view] = useState<{ item: Pick; text: string }>();
  const [pending, wait] = useState(false);
  const work = useRef<AbortController | null>(null);
  const input = useRef<HTMLInputElement>(null);
  const device = useRef<HTMLInputElement>(null);
  const title = t("Choose context", "选择上下文");
  useLayoutEffect(() => {
    input.current?.focus();
    return () => work.current?.abort();
  }, []);
  useEffect(() => {
    if (native) return;
    const controller = new AbortController();
    const timer = window.setTimeout(() => {
      void candidates(user, sid, query, controller.signal).then(
        (result) => {
          if (!controller.signal.aborted) show(result);
        },
        () => {
          if (!controller.signal.aborted) show([]);
        },
      );
    }, 180);
    return () => {
      clearTimeout(timer);
      controller.abort();
    };
  }, [user, sid, query, native]);
  const files =
    matches?.filter(
      (f) => !picks.some((p) => "path" in p && p.path === f.path),
    ) ?? [];
  function change(term: string) {
    selectNative(false);
    show(undefined);
    select(0);
    search(term);
  }
  async function run(action: (signal: AbortSignal) => Promise<void>) {
    if (work.current) return;
    const controller = new AbortController();
    work.current = controller;
    warn("");
    wait(true);
    try {
      await action(controller.signal);
      select(0);
    } catch (error) {
      if (!controller.signal.aborted)
        warn(
          error instanceof Failure && error.status === 413
            ? t(
                "Up to 8 files, 256 KiB each, 512 KiB total.",
                "最多 8 个文件，每个 256 KiB，共 512 KiB。",
              )
            : projectOnly
              ? t(
                  "Check the project file and access. Choose current project text.",
                  "请核对项目文件与权限，选择当前项目文本。",
                )
              : t(
                  "Check the file and access. Select current project text or device text and PNG.",
                  "请核对文件与权限。支持当前项目文本、设备文本和 PNG 图片。",
                ),
        );
    } finally {
      work.current = null;
      if (!controller.signal.aborted) {
        wait(false);
        input.current?.focus();
      }
    }
  }
  function add(files: File[]) {
    if (projectOnly) {
      warn(
        t(
          "Choose project text. Device files are unavailable.",
          "请选用项目文本。当前不可添加设备文件。",
        ),
      );
      return;
    }
    void run(async (signal) => {
      const next = await addDevice(picks, files);
      signal.throwIfAborted();
      set(next);
      view({ item: next.at(-1)!, text: "" });
    });
  }
  function choose(file: Match) {
    if (file.directory) {
      change(file.path + "/");
      input.current?.focus();
      return;
    }
    void run(async (signal) => {
      const [item] = await contextFiles(user, sid, [file.path], signal, native);
      check(item);
      const next = [...picks, item];
      limits(next);
      signal.throwIfAborted();
      set(next);
      view({ item, text: "" });
    });
  }
  function inspect(item: Pick) {
    if ("key" in item) {
      view({ item, text: "" });
      return;
    }
    void run(async (signal) => {
      const { page } = await sessionReview(
        user,
        sid,
        { kind: "file", path: item.path, offset: 0 },
        signal,
      );
      check(page.kind === "file");
      const [current] = await contextFiles(user, sid, [item.path], signal);
      check(
        current?.version === item.version && current.sha256 === item.sha256,
      );
      signal.throwIfAborted();
      view({ item, text: printable(page.content) + (page.next ? "…" : "") });
    });
  }
  return (
    <Modal label={title} cancel={() => close()}>
      <div
        className="palette-content context-picker"
        onDragOver={(e) => {
          if (e.dataTransfer.types.includes("Files")) e.preventDefault();
        }}
        onDrop={(e) => {
          if (e.dataTransfer.types.includes("Files")) {
            e.preventDefault();
            add([...e.dataTransfer.files]);
          }
        }}
        onPaste={(e) => {
          if (e.clipboardData.files.length) {
            e.preventDefault();
            add([...e.clipboardData.files]);
          }
        }}
      >
        <h2>{title}</h2>
        <p>
          {root} ·{" "}
          {projectOnly
            ? t(
                `Selected project text goes to ${recipient} when you send.`,
                `发送时会将选中的项目文本交给 ${recipient}。`,
              )
            : t(
                `Project files go to ${recipient} this turn. Device files stay here until you upload and send to `,
                `本轮将项目引用交给 ${recipient}。点击上传并发送后才上传设备文件到 `,
              )}
          {!projectOnly && location.host}
        </p>
        <label>
          {t("Find files", "查找文件")}
          <input
            autoComplete="off"
            readOnly={pending}
            value={query}
            ref={input}
            placeholder={t("Relative path or content", "相对路径或内容")}
            onChange={(e) => change(e.target.value)}
            aria-controls="palette-results"
            aria-activedescendant={files[index] ? "match-" + index : undefined}
            onKeyDown={(e) => {
              if (
                e.nativeEvent.isComposing ||
                e.altKey ||
                e.metaKey ||
                e.ctrlKey ||
                e.shiftKey ||
                pending
              )
                return;
              if (e.key === "Enter" && files[index]) {
                e.preventDefault();
                choose(files[index]);
              } else if (
                files.length &&
                (e.key === "ArrowUp" || e.key === "ArrowDown")
              ) {
                e.preventDefault();
                const next =
                  (index + files.length + (e.key === "ArrowDown" ? 1 : -1)) %
                  files.length;
                select(next);
                document
                  .getElementById("match-" + next)
                  ?.scrollIntoView({ block: "nearest" });
              }
            }}
          />
        </label>
        {claude && (
          <button
            type="button"
            disabled={
              pending || !query.trim() || Array.from(query).length > 128
            }
            onClick={() => {
              selectNative(true);
              show(undefined);
              void run(async (signal) => {
                try {
                  const list = await claudeSuggestions(
                    user,
                    sid,
                    query,
                    signal,
                  );
                  signal.throwIfAborted();
                  show(list);
                } catch (e) {
                  if (!signal.aborted) show([]);
                  throw e;
                }
              });
            }}
          >
            {native
              ? t("Recheck with Claude Code", "用 Claude Code 复查")
              : t("Find with Claude Code", "用 Claude Code 查找")}
          </button>
        )}
        <div id="palette-results">
          {!matches ? (
            <p role="status">{t("Searching…", "正在查找…")}</p>
          ) : (
            !files.length &&
            !picks.length && (
              <p>
                {t(
                  "No match. Check access or try a relative path.",
                  "没有匹配项。请核对权限或尝试相对路径。",
                )}
              </p>
            )
          )}
          {files.map((file, i) => (
            <button
              id={"match-" + i}
              key={file.path}
              data-selected={index === i}
              aria-label={
                (file.directory
                  ? t("Open folder ", "打开目录 ")
                  : t("Select project file ", "选择项目文件 ")) + file.path
              }
              aria-pressed={false}
              disabled={pending}
              onClick={() => choose(file)}
            >
              <bdi>
                {file.path}
                {file.directory ? "/" : ""}
              </bdi>
              <span>{native ? "Claude Code" : t("Project", "远程项目")}</span>
            </button>
          ))}
          {picks.map((p, i) => {
            const remote = "path" in p;
            const name = remote ? p.path : p.name;
            const source = remote
              ? t("project", "项目")
              : t("device", "此设备");
            const fingerprint = (remote ? p.version : p.sha256).slice(0, 8);
            return (
              <div data-selected="true" key={remote ? p.path : p.key}>
                <button
                  aria-label={
                    t("Deselect ", "取消选择 ") +
                    source +
                    " · " +
                    name +
                    " · " +
                    fingerprint
                  }
                  aria-pressed="true"
                  disabled={pending || (!remote && !!p.upload)}
                  onClick={() => {
                    set(picks.filter((_, j) => j !== i));
                    if (preview?.item === p) view(undefined);
                    warn("");
                    input.current?.focus();
                  }}
                >
                  <bdi>{name}</bdi>
                  <span>
                    {remote ? t("Project", "项目") : t("Device", "此设备")} ·{" "}
                    {p.size} B · {(remote ? p.version : p.sha256).slice(0, 8)} ✓
                  </span>
                </button>
                <button
                  aria-label={
                    t("Preview ", "预览 ") +
                    source +
                    " · " +
                    name +
                    " · " +
                    fingerprint
                  }
                  disabled={pending}
                  onClick={() => inspect(p)}
                >
                  {t("Preview", "预览")}
                </button>
              </div>
            );
          })}
        </div>
        {error && <div role="alert">{error}</div>}
        <div className="foot">
          <button onClick={() => close()}>{t("Cancel", "取消")}</button>
          {!projectOnly && (
            <>
              <input
                type="file"
                hidden
                multiple
                ref={device}
                onChange={(e) => {
                  const files = Array.from(e.target.files ?? []);
                  e.target.value = "";
                  if (files.length) add(files);
                }}
              />
              <button
                disabled={pending}
                onClick={() => device.current?.click()}
              >
                {t("From device", "从此设备选择")}
              </button>
            </>
          )}
          <button
            className="primary"
            disabled={pending || !!error}
            onClick={() => close(picks)}
          >
            {t("Add to draft", "放入草稿")} · {picks.length}
          </button>
        </div>
        {preview && (
          <div className="context-preview">
            <strong>
              {"path" in preview.item ? preview.item.path : preview.item.name}
            </strong>{" "}
            · {preview.item.mediaType}
            {"path" in preview.item ? (
              <pre>{preview.text}</pre>
            ) : (
              <DevicePreview key={preview.item.key} file={preview.item} t={t} />
            )}
          </div>
        )}
        <div className="context-preview">
          {t("Draft preview", "草稿预览")}
          <pre>{printable(draft)}</pre>
        </div>
      </div>
    </Modal>
  );
}
