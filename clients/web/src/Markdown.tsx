import { memo, useRef, useState, type ReactNode } from "react";
import { highlight } from "./highlight";
import type { Copy } from "./Access";

export function printable(value: string) {
  return value.replace(
    /[\p{Cc}\p{Bidi_Control}\p{Cs}\u2028\u2029\u206a-\u206f]/gu,
    (c) =>
      c === "\n" || c === "\t"
        ? c
        : "\\u" + c.charCodeAt(0).toString(16).padStart(4, "0"),
  );
}

function CodeBlock({
  body,
  complete,
  language,
  t,
}: {
  body: string;
  complete: boolean;
  language: string;
  t: Copy;
}) {
  const code = body.replaceAll("\r\n", "\n");
  const visible = printable(code);
  const limit = 32 * 1024;
  const copyable =
    complete &&
    code.trim().length > 0 &&
    visible === code &&
    body.length <= limit &&
    new TextEncoder().encode(body).length <= limit;
  const node = useRef<HTMLElement>(null);
  const [copied, setCopied] = useState<string>();
  async function copy() {
    if (!copyable) return;
    try {
      await navigator.clipboard.writeText(code);
      setCopied(code);
    } catch {
      const selection = window.getSelection();
      if (node.current && selection) selection.selectAllChildren(node.current);
      setCopied("");
    }
  }
  return (
    <div className="code-block">
      <div>
        <small>{language}</small>
        {copyable && copied !== undefined && (
          <small role="status">
            {copied === code
              ? t("Copied", "已复制")
              : copied === ""
                ? t("Use your device’s Copy action", "请使用设备的复制功能")
                : null}
          </small>
        )}
        {copyable ? (
          <button type="button" onClick={copy}>
            {t("Copy code", "复制代码")}
          </button>
        ) : (
          <small>
            {complete
              ? t("Select manually", "请手动选择")
              : t("Incomplete", "未闭合")}
          </small>
        )}
      </div>
      <pre tabIndex={0}>
        <code ref={node}>{highlight(visible)}</code>
      </pre>
    </div>
  );
}

// Only a bounded set of inert formatting tokens becomes DOM. Never parse
// HTML, activate a link or fetch a resource suggested by an answer.
function inline(value: string) {
  const words = value.split(/(`[^`\n]+`|\*\*[^*\n]+\*\*|\*[^*\n]+\*)/g);
  if (words.length > 1024) return value;
  return words.map((word, i) => {
    if (i % 2 === 0) return word;
    if (word.startsWith("`")) return <code key={i}>{word.slice(1, -1)}</code>;
    if (word.startsWith("**"))
      return <strong key={i}>{word.slice(2, -2)}</strong>;
    return <em key={i}>{word.slice(1, -1)}</em>;
  });
}

export const Markdown = memo(function Markdown({
  value,
  t,
}: {
  value: string;
  t: Copy;
}) {
  // Parse the native lines before escaping controls. CRLF counts toward
  // the copy budget but contributes only one newline to the clipboard.
  const text = value;
  const parts: ReactNode[] = [];
  const fence = /(?:^|(?<=\n)) {0,3}(`{3,}|~{3,})([^\n]*)\n?/g;
  let index = 0;
  function prose(to: number) {
    const block = printable(text.slice(index, to).replaceAll("\r\n", "\n"));
    if (!block) return;
    if (block.length > 65536) {
      parts.push(block);
      return;
    }
    const bits = block.split(/^(#{1,6} [^\n]+|> [^\n]+)\n?/gm);
    if (bits.length > 256) {
      parts.push(block);
      return;
    }
    parts.push(
      <div key={index}>
        {bits.map((bit, i) => {
          if (i % 2 === 0) return inline(bit.replace(/^[-*+] /gm, "• "));
          if (bit.startsWith("> "))
            return <blockquote key={i}>{inline(bit.slice(2))}</blockquote>;
          return <h3 key={i}>{inline(bit.slice(bit.indexOf(" ") + 1))}</h3>;
        })}
      </div>,
    );
  }
  while (parts.length < 128) {
    const start = fence.exec(text);
    if (!start) break;
    prose(start.index);
    const marker = start[1]!,
      from = fence.lastIndex;
    let end: RegExpExecArray | null;
    while (
      (end = fence.exec(text)) &&
      !(end[1]?.startsWith(marker) && /^[ \t]*\r?$/.test(end[2]!))
    )
      continue;
    parts.push(
      <CodeBlock
        key={"code-" + start.index}
        body={text.slice(from, end?.index)}
        complete={!!end}
        language={printable(start[2]!.trim().slice(0, 48))}
        t={t}
      />,
    );
    index = end ? fence.lastIndex : text.length;
    if (!end) break;
  }
  prose(text.length);
  return parts;
});
