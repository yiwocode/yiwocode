import {
  useLayoutEffect,
  useRef,
  useState,
  type ClipboardEvent,
  type DragEvent,
} from "react";
import type { Copy } from "./Access";
import { Failure } from "./api";
import {
  catalog,
  review,
  status,
  verify,
  type Context,
  type Picked,
  type Review,
} from "./inputs";

export function useFiles(enabled: boolean) {
  const [open, show] = useState(false);
  const [items, set] = useState<Picked[]>([]);
  const [path, edit] = useState("");
  const [invalid, warn] = useState(false);
  const [pending, wait] = useState(false);
  function update(next: Picked[]) {
    if (pending) return;
    show(true);
    const paths = next.flatMap((i) => ("path" in i ? [i.path] : []));
    const sizes = next.flatMap((i) => ("file" in i ? [i.file.size] : []));
    const bad =
      next.length > 8 ||
      new Set(paths).size !== paths.length ||
      sizes.some((n) => n > 262144) ||
      sizes.reduce((a, b) => a + b, 0) > 524288;
    warn(bad);
    if (!bad) {
      set(next);
      edit("");
    }
  }
  function add(files: FileList) {
    if (!enabled || !files.length || pending) return;
    if (files.length > 8) {
      show(true);
      warn(true);
      return;
    }
    update([
      ...items,
      ...Array.from(files, (file) => ({ file, key: crypto.randomUUID() })),
    ]);
  }
  function onPaste(e: ClipboardEvent) {
    if (!e.clipboardData.files.length) return;
    e.preventDefault();
    add(e.clipboardData.files);
  }
  function onDrop(e: DragEvent) {
    if (!e.dataTransfer.types.includes("Files")) return;
    e.preventDefault();
    add(e.dataTransfer.files);
  }
  function onDragOver(e: DragEvent) {
    if (e.dataTransfer.types.includes("Files")) e.preventDefault();
  }
  return {
    open,
    show,
    items,
    path,
    edit,
    invalid,
    pending,
    wait,
    update,
    add,
    events: { onPaste, onDrop, onDragOver },
  };
}

type Props = Omit<Context, "signal"> & {
  t: Copy;
  files: ReturnType<typeof useFiles>;
  disabled: boolean;
  denied: (error: unknown) => void;
};

export function InputTools(props: Props) {
  const { t, files: f, disabled, room, options } = props;
  const toggle = useRef<HTMLButtonElement>(null);
  const path = useRef<HTMLInputElement>(null);
  const composing = useRef(false);
  function addPath() {
    if (!f.path || f.pending || disabled) return;
    f.update([...f.items, { path: f.path, key: crypto.randomUUID() }]);
    path.current?.focus();
  }
  return (
    <section className="input-tools">
      <button
        ref={toggle}
        aria-expanded={f.open}
        onClick={() => f.show(!f.open)}
      >
        {t("Files and native commands", "文件与原生命令")}
        {f.items.length ? " · " + f.items.length : ""}
      </button>
      {(f.open || f.pending || f.items.length > 0) && (
        <div hidden={!f.open}>
          <fieldset disabled={disabled || f.pending} {...f.events}>
            <label className="file-picker">
              {t("Choose local files", "选择本地文件")}
              <input
                type="file"
                multiple
                onChange={(e) => {
                  if (e.target.files) f.add(e.target.files);
                  e.target.value = "";
                }}
              />
            </label>
            <p>
              {t(
                "Drop files or paste a PNG into Message. Up to 8 files, 256 KiB each and 512 KiB total.",
                "可将文件拖入消息框，或粘贴 PNG。最多 8 项，每项 256 KiB，合计 512 KiB。",
              )}
            </p>
            <div className="reference">
              <label>
                {t("Project path", "项目路径")}
                <input
                  ref={path}
                  maxLength={4096}
                  value={f.path}
                  onChange={(e) => f.edit(e.target.value)}
                  onCompositionStart={() => {
                    composing.current = true;
                  }}
                  onCompositionEnd={() => {
                    composing.current = false;
                  }}
                  onBlur={() => {
                    composing.current = false;
                  }}
                  onKeyDown={(e) => {
                    if (
                      e.key === "Enter" &&
                      !composing.current &&
                      !e.nativeEvent.isComposing &&
                      e.nativeEvent.keyCode !== 229
                    ) {
                      e.preventDefault();
                      addPath();
                    }
                  }}
                />
              </label>
              <button disabled={!f.path} onClick={addPath}>
                {t("Add reference", "添加引用")}
              </button>
            </div>
          </fieldset>
          {f.invalid && (
            <p role="alert">
              {t(
                "Duplicate path or file limit exceeded. Selection unchanged.",
                "路径重复或文件超限，选择未变。",
              )}
            </p>
          )}
          <Actions
            {...props}
            key={JSON.stringify([
              room.epoch,
              room.revision,
              room.bindingId,
              options,
              f.invalid,
              !!f.path,
              f.items.map((i) => i.key),
            ])}
          />
          {f.items.length > 0 && (
            <button
              disabled={f.pending}
              onClick={() => {
                f.update([]);
                toggle.current?.focus();
              }}
            >
              {t("Clear files", "清空文件")}
            </button>
          )}
        </div>
      )}
      {f.items.length > 0 && (
        <p>
          {t(
            "File review only. Clear files to send text. Uploaded files remain in the session.",
            "仅核对文件。清空选择后可发送文本，已上传的文件仍留在会话中。",
          )}
        </p>
      )}
    </section>
  );
}

function Actions({
  t,
  user,
  room,
  options,
  disabled,
  files: f,
  denied,
}: Props) {
  const [reviewed, setReview] = useState<Review>();
  const [verified, confirm] = useState("");
  const [entries, list] = useState<Awaited<ReturnType<typeof catalog>>>();
  const [result, report] = useState<Awaited<ReturnType<typeof status>>>();
  const [error, fail] = useState<
    "upload" | "unsupported" | "size" | "unknown"
  >();
  const job = useRef<AbortController | null>(null);
  const controls = useRef<HTMLFieldSetElement>(null);
  const wait = f.wait;
  useLayoutEffect(() => {
    const stop = () => job.current?.abort();
    window.addEventListener("pagehide", stop);
    return () => {
      window.removeEventListener("pagehide", stop);
      stop();
      wait(false);
    };
  }, [wait]);
  async function run(action: "review" | "upload" | "catalog" | "status") {
    if (disabled || job.current || !navigator.onLine) return;
    const controller = new AbortController();
    job.current = controller;
    const c = { user, room, options, signal: controller.signal };
    const focused = document.activeElement;
    fail(undefined);
    wait(true);
    try {
      if (action === "review") {
        confirm("");
        setReview(undefined);
        setReview(await review(c, f.items));
      } else if (action === "upload" && reviewed) {
        confirm(await verify(c, reviewed));
      } else if (action === "catalog") {
        report(undefined);
        list(undefined);
        list(await catalog(c));
      } else if (action === "status") {
        report(undefined);
        report(await status(c));
      }
    } catch (e) {
      if (c.signal.aborted) return;
      if (e instanceof Failure && [401, 403, 404].includes(e.status)) {
        denied(e);
        return;
      }
      if (action === "upload") {
        setReview(undefined);
        confirm("");
      }
      fail(
        action === "upload"
          ? "upload"
          : e instanceof Failure && e.status === 422
            ? "unsupported"
            : e instanceof Failure && e.status === 413
              ? "size"
              : "unknown",
      );
    } finally {
      if (!c.signal.aborted) {
        job.current = null;
        wait(false);
        requestAnimationFrame(() => {
          if (document.activeElement !== document.body || !controls.current)
            return;
          if (
            focused instanceof HTMLButtonElement &&
            focused.isConnected &&
            !focused.matches(":disabled")
          )
            focused.focus({ preventScroll: true });
          else controls.current.focus({ preventScroll: true });
        });
      }
    }
  }
  const callable = entries?.some(
    (e) =>
      e.kind === "command" && e.status === "available" && e.name === "/status",
  );
  return (
    <fieldset ref={controls} tabIndex={-1} disabled={disabled || f.pending}>
      {f.items.length > 0 && (
        <section aria-label={t("File review", "文件核对")}>
          <ol>
            {f.items.map((item, i) => {
              const meta = reviewed?.items[i]?.meta;
              return (
                <li key={item.key}>
                  <div>
                    <small>
                      {"file" in item
                        ? t("Local file", "本地文件")
                        : t("Project file", "项目文件")}
                    </small>{" "}
                    <bdi>{"file" in item ? item.file.name : item.path}</bdi>
                    {meta && (
                      <>
                        <br />
                        {meta.size} B · {meta.mediaType}
                        <code>SHA-256 · {meta.sha256}</code>
                      </>
                    )}
                  </div>
                  <button
                    aria-label={t("Remove file ", "移除文件 ") + (i + 1)}
                    onClick={() => f.update(f.items.filter((p) => p !== item))}
                  >
                    {t("Remove", "移除")}
                  </button>
                </li>
              );
            })}
          </ol>
          {reviewed && (
            <>
              <strong>
                {room.profile} · {reviewed.settings.model} ·{" "}
                {reviewed.settings.reasoning} · {reviewed.total} B
              </strong>
              <p>
                {location.host} · {t("Session", "会话")} <code>{room.sid}</code>
                {t("Binding", "绑定")} <code>{room.bindingId}</code>
              </p>
              {reviewed.items.some((item) => item.path === undefined) && (
                <p>
                  {t(
                    "Uploading stores local files in this session. Readers with the attachment ID can download them before any message is sent.",
                    "上传会将本地文件存入此会话。即使尚未发送消息，持附件 ID 的会话读者也能下载。",
                  )}
                </p>
              )}
            </>
          )}
          <div className="session-actions">
            <button disabled={!!f.path} onClick={() => void run("review")}>
              {t("Review files", "预览文件")}
            </button>
            {reviewed && !verified && (
              <button className="primary" onClick={() => void run("upload")}>
                {reviewed.items.some((item) => item.path === undefined)
                  ? t("Upload and verify", "上传并核对")
                  : t("Verify references", "核对引用")}
              </button>
            )}
          </div>
          {verified && (
            <p role="status">
              {t(
                "Verified " +
                  f.items.length +
                  (f.items.length === 1 ? " file" : " files"),
                "已核对 " + f.items.length + " 项",
              )}{" "}
              · {t("No agent delivery", "未发送给智能体")}
              <code>
                {t("Selection", "选择摘要")} · {verified}
              </code>
            </p>
          )}
        </section>
      )}
      <h4>{t("Native commands", "原生命令")}</h4>
      <p>
        {t(
          "Native commands use session settings. Turn overrides apply only to file review and the next message.",
          "原生命令使用会话设置。单轮覆盖仅适用于文件预览和下一条消息。",
        )}
      </p>
      <button onClick={() => void run("catalog")}>
        {t("Load native catalog", "读取原生目录")}
      </button>
      {entries &&
        (entries.length ? (
          <ul>
            {entries.map((e) => (
              <li key={e.kind + "-" + e.name}>
                <bdi>{e.name}</bdi>{" "}
                <small>
                  {e.kind} · {e.status}
                </small>
              </li>
            ))}
          </ul>
        ) : (
          <p>{t("No extension interface", "无扩展接口")}</p>
        ))}
      {callable && (
        <button onClick={() => void run("status")}>
          {t("Run /status", "运行 /status")}
        </button>
      )}
      {result && (
        <section aria-label={t("Native result", "原生命令结果")}>
          <p role="status">
            {result.command} · {result.model} · {result.reasoning}
          </p>
          {t("Binding", "绑定")} <code>{room.bindingId}</code>
          {t("Request", "请求")} <code>{result.requestId}</code>
        </section>
      )}
      {f.pending && <p role="status">{t("Checking…", "正在核对…")}</p>}
      {error && (
        <p role="alert">
          {error === "upload"
            ? t(
                "Could not verify all files. Some uploads may be stored. Check before retrying.",
                "未能核实全部文件。部分上传可能已保存，请先核对。",
              )
            : error === "unsupported"
              ? t(
                  "This target does not support the selection.",
                  "目标不支持所选内容。",
                )
              : error === "size"
                ? t("The selection exceeds 512 KiB.", "所选文件超过 512 KiB。")
                : t(
                    "Could not verify the result. Review the target and selection.",
                    "结果无法核实，请检查目标与选择。",
                  )}
        </p>
      )}
    </fieldset>
  );
}
