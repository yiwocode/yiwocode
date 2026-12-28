import { memo, useState } from "react";
import { useText, Tool, toast } from "./UI";
import { Icon } from "./Symbols";
export function printable(value: string) {
  return value.replace(
    /[\p{Cc}\p{Bidi_Control}\p{Cs}\u2028\u2029\u206a-\u206f]/gu,
    (c) =>
      c === "\n" || c === "\t"
        ? c
        : "\\u" + c.charCodeAt(0).toString(16).padStart(4, "0"),
  );
}
function inline(line: string) {
  return line
    .split(/(\x60[^\x60\n]+\x60|\*\*[^*\n]+\*\*)/g)
    .map((part, index) =>
      index % 2 === 0 ? (
        part
      ) : part.startsWith("*") ? (
        <strong key={index}>{part.slice(2, -2)}</strong>
      ) : (
        <code key={index}>{part.slice(1, -1)}</code>
      ),
    );
}
export const Answer = memo(function Answer({ value }: { value: string }) {
  const t = useText();
  const segments = printable(value).split(/^\x60\x60\x60/gm);
  return (
    <>
      {segments.map((block, i) => {
        if (i % 2) {
          const split = block.indexOf("\n"),
            language = split < 0 ? "" : block.slice(0, split);
          const code = block.slice(split + 1);
          return (
            <section className="patch" key={i}>
              <div className="row patchTop">
                <Icon name="terminal" />
                <b className="grow cut">{language}</b>
                <Tool
                  icon="copy"
                  label={t("Copy code", "复制代码")}
                  onClick={() =>
                    navigator.clipboard
                      .writeText(code)
                      .catch(() => toast(t("Copy failed", "复制失败")))
                  }
                />
              </div>
              <pre className="terminal">{code}</pre>
            </section>
          );
        }
        return block.trim() ? (
          <p className="replyText" key={i}>
            {inline(block.trim())}
          </p>
        ) : null;
      })}
    </>
  );
});
export function Question({
  initial,
  remember,
  later,
  prompt,
  accept,
  options,
  submit,
  enabled,
}: {
  initial: string;
  remember: (value: string) => void;
  later: () => void;
  prompt: string;
  accept: (v: string) => boolean;
  options?: string[] | undefined;
  submit: (v: string) => void;
  enabled: boolean;
}) {
  const [value, edit] = useState(initial),
    t = useText();
  return (
    <div className="card decision">
      <b>{prompt}</b> <button onClick={later}>{t("Later", "稍后处理")}</button>
      {options ? (
        <div className="cluster">
          {options.map((v) => (
            <button
              className="border"
              key={v}
              disabled={!enabled || !accept(v)}
              onClick={() => submit(v)}
            >
              {v}
            </button>
          ))}
        </div>
      ) : (
        <>
          <textarea
            aria-label={t("Requested input", "请求输入")}
            className="field"
            value={value}
            onChange={(e) => {
              edit(e.target.value);
              remember(e.target.value);
            }}
          />
          <button
            className="primary"
            disabled={!enabled || !accept(value)}
            onClick={() => submit(value)}
          >
            {t("Reply", "回答")}
          </button>
        </>
      )}
    </div>
  );
}
