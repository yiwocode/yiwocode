import { ThinkingModes } from "./ModelPicker";
import { useContext, useLayoutEffect, useRef, useState } from "react";
import type { Copy } from "./Access";
import type { Display } from "./display";
import { ThinkingPreference } from "./Preferences";

export function Thinking({
  value,
  t,
}: {
  value: Display["thinking"] | undefined;
  t: Copy;
}) {
  const mode = useContext(ThinkingPreference);
  // Keep only a turn ID during snapshot catch-up. Never retain the
  // previous text or render it without a current authorized display.
  const [expandedTurn, expand] = useState<string>();
  if (!value) return null;
  return (
    <Content
      key={JSON.stringify([mode, value.turnId])}
      mode={mode}
      value={value}
      t={t}
      expanded={expandedTurn === value.turnId}
      toggle={() =>
        expand(expandedTurn === value.turnId ? undefined : value.turnId)
      }
    />
  );
}

function Content({
  expanded,
  toggle,
  mode,
  value,
  t,
}: {
  expanded: boolean;
  toggle: () => void;
  mode: import("./Preferences").ThinkingMode;
  value: NonNullable<Display["thinking"]>;
  t: Copy;
}) {
  const [paused, pause] = useState(false);
  const box = useRef<HTMLDivElement>(null);
  const preview = useRef<HTMLSpanElement>(null);
  const { status, text, limited } = value;
  const inferred = status === "receiving";
  const active = status === "active" || inferred;
  const label = active
    ? inferred
      ? t("Receiving thinking…", "正在接收思考…")
      : t("Thinking…", "思考中…")
    : t("Thinking", "思考内容");
  const compact = mode === "compact";
  const open = mode === "fixed" || (compact && expanded);
  useLayoutEffect(() => {
    const line = preview.current;
    if (line) line.scrollLeft = line.scrollWidth;
    const node = box.current;
    if (node && !paused) node.scrollTop = node.scrollHeight;
  }, [text, paused, open, mode]);
  useLayoutEffect(() => {
    const node = box.current;
    if (!node || paused) return;
    const resize = new ResizeObserver(() => {
      node.scrollTop = node.scrollHeight;
    });
    resize.observe(node);
    return () => resize.disconnect();
  }, [paused, open, mode]);
  if (mode === "status" || !text)
    return active ? (
      <div className="thinking" role="status">
        {label}
      </div>
    ) : null;
  return (
    <div className="thinking">
      <div>
        {compact ? (
          <button
            type="button"
            aria-expanded={open}
            aria-label={
              open
                ? t("Collapse thinking", "折叠思考")
                : t("Expand thinking", "展开思考")
            }
            onClick={() => {
              toggle();
              pause(false);
            }}
          >
            {open ? "▾ " : "▸ "}
            {label}
            {!open && (
              <span ref={preview} aria-hidden="true">
                {text}
              </span>
            )}
          </button>
        ) : (
          <strong>{label}</strong>
        )}
        <ThinkingModes compact t={t} />
        {limited && <small>{t("Partial", "部分内容")}</small>}
        {open && paused && (
          <button
            type="button"
            onClick={() => {
              box.current?.focus();
              pause(false);
            }}
          >
            {t("Latest", "回到最新")}
          </button>
        )}
      </div>
      {open && (
        <div
          ref={box}
          className={compact ? "thinking-full" : "thinking-fixed"}
          role="region"
          tabIndex={0}
          aria-label={t("Thinking content", "思考内容")}
          onKeyDown={(e) => {
            if (e.key !== "Home" && e.key !== "End") return;
            e.preventDefault();
            const end = e.key === "End";
            e.currentTarget.scrollTop = end ? e.currentTarget.scrollHeight : 0;
            pause(!end);
          }}
          onScroll={({ currentTarget: node }) =>
            pause(node.scrollHeight - node.scrollTop - node.clientHeight > 2)
          }
        >
          {text}
        </div>
      )}
    </div>
  );
}
