import { msg, type Copy } from "./i18n";
import type { Tool as Run } from "./messages";
import type { ReactNode } from "react";
import { memo, useMemo, useState } from "react";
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
export async function copyText(value: string, t: Copy) {
  try {
    await navigator.clipboard.writeText(value);
    toast(msg(t, "reading.copied"));
  } catch {
    toast(msg(t, "reading.copyFailed"));
  }
}

function inline(line: string) {
  return line
    .split(/(\x60[^\x60\n]+\x60|\*\*[^*\n]+\*\*|\*[^*\n]+\*|_[^_\n]+_)/g)
    .map((part, i) =>
      i % 2 === 0 ? (
        part
      ) : part.startsWith("**") ? (
        <strong key={i}>{part.slice(2, -2)}</strong>
      ) : part.startsWith("\x60") ? (
        <code key={i}>{part.slice(1, -1)}</code>
      ) : (
        <em key={i}>{part.slice(1, -1)}</em>
      ),
    );
}
export const Answer = memo(function Answer({ value }: { value: string }) {
  const t = useText(),
    lines = printable(value.replace(/\r\n/g, "\n")).split("\n"),
    out: ReactNode[] = [];
  const marker = /^ {0,3}(\x60{3,}|~{3,})(.*)$/;
  const list = /^\s*([-+*]|\d+\.)\s+(.+)$/;
  for (let i = 0; i < lines.length;) {
    const key = i,
      line = lines[i++]!,
      fence = marker.exec(line),
      heading = /^(#{1,6})\s+(.+)$/.exec(line),
      item = list.exec(line);
    if (fence) {
      const start = i;
      for (; i < lines.length; i++) {
        const end = marker.exec(lines[i]!);
        if (end && end[1]!.startsWith(fence[1]!) && !end[2]!.trim()) break;
      }
      const closed = i < lines.length,
        code =
          lines.slice(start, i).join("\n") + (closed && i > start ? "\n" : "");
      if (closed) i++;
      out.push(
        <section className="outlineCode" key={key}>
          <div className="between">
            <b className="cut">{fence[2]?.trim()}</b>
            {closed && (
              <Tool
                icon="copy"
                label={msg(t, "reading.copyCode")}
                onClick={() => copyText(code, t)}
              />
            )}
          </div>
          <pre className="terminal">
            <code>{code}</code>
          </pre>
        </section>,
      );
    } else if (heading) {
      const H = ("h" + heading[1]!.length) as
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6";
      out.push(<H key={key}>{inline(heading[2]!)}</H>);
    } else if (item) {
      const ordered = item[1]!.endsWith("."),
        items = [item[2]!];
      while (i < lines.length) {
        const next = list.exec(lines[i]!);
        if (!next || next[1]!.endsWith(".") !== ordered) break;
        items.push(next[2]!);
        i++;
      }
      const List = ordered ? "ol" : "ul";
      out.push(
        <List key={key} start={ordered ? parseInt(item[1]!) : undefined}>
          {items.map((text, n) => (
            <li key={n}>{inline(text)}</li>
          ))}
        </List>,
      );
    } else if (/^>/.test(line)) {
      const quote = [line];
      while (lines[i]?.startsWith(">")) quote.push(lines[i++]!);
      out.push(
        <blockquote className="replyText" key={key}>
          {inline(quote.map((s) => s.replace(/^> ?/, "")).join("\n"))}
        </blockquote>,
      );
    } else if (line.trim()) {
      const start = i - 1;
      while (
        lines[i]?.trim() &&
        !marker.test(lines[i]!) &&
        !list.test(lines[i]!) &&
        !/^(>|#{1,6}\s)/.test(lines[i]!)
      )
        i++;
      out.push(
        <p className="replyText" key={key}>
          {inline(lines.slice(start, i).join("\n"))}
        </p>,
      );
    }
  }
  return <>{out}</>;
});

export function toolStatus({ interrupted, finish }: Run, t: Copy) {
  return interrupted
    ? msg(t, "reading.interruptedOutcomeUnknown")
    : !finish
      ? msg(t, "reading.running")
      : finish.type === "tool.failed" ||
          (finish.detail && finish.detail !== "0")
        ? msg(t, "inspector.failed")
        : msg(t, "actions.completed");
}
export function executionLog(runs: Run[], t: Copy) {
  return runs
    .map((run) =>
      [
        "$ " + printable(run.start.detail || run.start.label),
        printable(run.output),
        run.omitted ? msg(t, "reading.outputBeyond2MiBOmitted") : "",
        toolStatus(run, t) +
          (run.finish?.detail
            ? " · " + msg(t, "reading.exitCode") + printable(run.finish.detail)
            : ""),
      ]
        .filter(Boolean)
        .join("\n"),
    )
    .join("\n\n");
}
export function ToolResult({
  run,
  expanded,
  change,
}: {
  run: Run;
  expanded?: boolean;
  change?: (open: boolean) => void;
}) {
  const t = useText(),
    { start, finish, omitted } = run;
  const output = useMemo(() => printable(run.output), [run.output]);
  const status = toolStatus(run, t);
  return (
    <details open={expanded} onToggle={(e) => change?.(e.currentTarget.open)}>
      <summary>
        <Icon name="terminal" />
        <span className="grow cut">
          {printable(start.detail || start.label)}
        </span>
        <small>
          {status}
          {finish?.detail && " · " + msg(t, "reading.exitCode") + finish.detail}
        </small>
      </summary>
      {omitted && (
        <p className="banner">{msg(t, "reading.outputBeyond2MiBOmitted")}</p>
      )}
      {output && (
        <>
          <pre className="terminal" tabIndex={0}>
            {output}
          </pre>
          <Tool
            icon="copy"
            label={msg(t, "reading.copyOutput")}
            onClick={() => copyText(output, t)}
          />
        </>
      )}
    </details>
  );
}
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
    <div className="card decision question">
      <b className="replyText">{printable(prompt)}</b>{" "}
      <button onClick={later}>{msg(t, "pane.later")}</button>
      {options ? (
        <div className="cluster">
          {options.map((v) => (
            <button
              className="border"
              key={v}
              disabled={!enabled || !accept(v)}
              aria-pressed={value === v}
              onClick={() => {
                edit(v);
                remember(v);
                submit(v);
              }}
            >
              {v === "yes"
                ? msg(t, "reading.yes")
                : v === "no"
                  ? msg(t, "reading.no")
                  : printable(v)}
            </button>
          ))}
        </div>
      ) : (
        <>
          <textarea
            aria-label={msg(t, "reading.requestedInput")}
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
            {msg(t, "reading.reply")}
          </button>
        </>
      )}
    </div>
  );
}
