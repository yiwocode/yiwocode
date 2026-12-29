import { msg, type Copy } from "./i18n";
import type { Tool as Run } from "./messages";
import type { ReactNode } from "react";
import { Lexer, type MarkedToken, type Tokens, type Token } from "marked";
import { Fragment, createElement, memo, useMemo, useState } from "react";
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

function completeCode(code: Tokens.Code) {
  if (code.codeBlockStyle === "indented") return true;
  const fence = /^ {0,3}(\x60{3,}|~{3,})/.exec(code.raw)?.[1];
  if (!fence) return false;
  return code.raw
    .split("\n")
    .slice(1)
    .some((line) => {
      const end = /^ {0,3}(\x60{3,}|~{3,})[ \t]*$/.exec(line)?.[1];
      return end?.startsWith(fence);
    });
}

// The lexer supplies structure only. Never interpret generated HTML, load
// remote media or turn a relative link into a request against this server.
function renderMarkdown(value: string, t: Copy) {
  const source = printable(value.replace(/\r\n/g, "\n"));
  const raw = <p className="replyText">{source}</p>;
  if (source.length > 262144 || /[>|*_\x60~[\]]{1024}/u.test(source))
    return raw;
  // Bound rectangular table expansion before GFM pads short rows.
  if (source.includes("|")) {
    const lines = source.split("\n");
    if (
      lines.some(
        (line) =>
          line.includes("|") && line.split("|").length * lines.length > 64000,
      )
    )
      return raw;
  }
  let budget = 16000;
  function nodes(tokens: Token[], depth = 0): ReactNode[] {
    if (depth > 48 || (budget -= tokens.length) < 0) throw new RangeError();
    return tokens.map((token, key) => {
      const node = token as MarkedToken;
      const children = (tokens: Token[]) => nodes(tokens, depth + 1);
      switch (node.type) {
        case "space":
        case "def":
          return null;
        case "hr":
          return <hr key={key} />;
        case "br":
          return <br key={key} />;
        case "escape":
          return node.text;
        case "text":
          return node.tokens ? (
            <Fragment key={key}>{children(node.tokens)}</Fragment>
          ) : (
            node.text
          );
        case "strong":
          return <strong key={key}>{children(node.tokens)}</strong>;
        case "em":
          return <em key={key}>{children(node.tokens)}</em>;
        case "del":
          return <del key={key}>{children(node.tokens)}</del>;
        case "codespan":
          return <code key={key}>{node.text}</code>;
        case "paragraph":
          return (
            <p key={key} className="replyText">
              {children(node.tokens)}
            </p>
          );
        case "blockquote":
          return <blockquote key={key}>{children(node.tokens)}</blockquote>;
        case "heading":
          return createElement(
            "h" + node.depth,
            { key },
            children(node.tokens),
          );
        case "link":
        case "image":
          return (
            <span className="replyLink" key={key}>
              {token.raw}
            </span>
          );
        case "list": {
          const List = node.ordered ? "ol" : "ul";
          return (
            <List
              key={key}
              start={typeof node.start === "number" ? node.start : undefined}
            >
              {node.items.map((item, i) => (
                <li key={i} className={item.task ? "task" : undefined}>
                  {children(item.tokens)}
                </li>
              ))}
            </List>
          );
        }
        case "checkbox":
          return (
            <input key={key} type="checkbox" disabled checked={node.checked} />
          );
        case "table": {
          const cells = (row: Tokens.TableCell[], Cell: "td" | "th") =>
            row.map((c, i) => (
              <Cell
                key={i}
                scope={Cell === "th" ? "col" : undefined}
                style={{ textAlign: c.align ?? "start" }}
              >
                {children(c.tokens)}
              </Cell>
            ));
          return (
            <div key={key} className="replyTable" tabIndex={0}>
              <table>
                <thead>
                  <tr>{cells(node.header, "th")}</tr>
                </thead>
                <tbody>
                  {node.rows.map((row, i) => (
                    <tr key={i}>{cells(row, "td")}</tr>
                  ))}
                </tbody>
              </table>
            </div>
          );
        }
        case "code": {
          const closed = completeCode(node);
          const code =
            node.text +
            (closed && node.text && !node.text.endsWith("\n") ? "\n" : "");
          return (
            <section className="outlineCode" key={key}>
              <div className="between">
                <b className="cut">{node.lang}</b>
                {closed && new TextEncoder().encode(code).length <= 32768 && (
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
            </section>
          );
        }
        default:
          return token.raw;
      }
    });
  }
  try {
    return nodes(Lexer.lex(source, { gfm: true }));
  } catch {
    return raw;
  }
}

export const Answer = memo(function Answer({ value }: { value: string }) {
  const t = useText();
  return (
    <div className="markdown">
      {useMemo(() => renderMarkdown(value, t), [value, t])}
    </div>
  );
});

type CurrentTurn = { turnId: string; state: string } | null | undefined;
function toolStatus(
  { interrupted, finish, start, output }: Run,
  t: Copy,
  active: CurrentTurn,
) {
  if (interrupted) return msg(t, "reading.interruptedOutcomeUnknown");
  if (finish)
    return finish.type === "tool.failed" ||
      (finish.detail && finish.detail !== "0")
      ? msg(t, "inspector.failed")
      : msg(t, "actions.completed");
  // Tool registration can precede native consent. A pending request describes
  // the turn, not necessarily one specific tool among concurrent operations.
  if (active && active.turnId === start.turnId) {
    if (active.state === "waiting_approval")
      return msg(t, "reading.awaitApproval");
    if (active.state === "waiting_input")
      return msg(t, "studio.waitingForInput");
    if (active.state === "unknown")
      return msg(t, "reading.interruptedOutcomeUnknown");
    if (active.state === "running" && output) return msg(t, "reading.running");
  }
  return msg(t, "reading.awaitResult");
}
function toolTitle(start: Run["start"], t: Copy) {
  switch (start.detail) {
    case "Command":
      return msg(t, "reading.runCommand");
    case "Search":
      return msg(t, "inspector.search");
    case "File read":
      return msg(t, "pane.readFiles");
    case "File change":
      return msg(t, "reading.editFiles");
    case "Host tool":
      return msg(t, "reading.hostTool");
    default:
      return printable(start.detail || start.label);
  }
}
// Only interpret escapes inside validated JSON. Preserve duplicate keys,
// number lexemes and literal backslashes, even in the readable view.
function jsonView(source: string) {
  if (!/^[{["]/.test(source)) return;
  try {
    const parsed: unknown = JSON.parse(source);
    if (typeof parsed === "string") return parsed.trim() ? parsed : source;
  } catch {
    return;
  }
  let view = "",
    depth = 0,
    prev = "";
  for (const [token] of source.matchAll(
    /"(?:\\.|[^"\\])*"|[{}[\],:]|[^\s{}[\],:"]+/gu,
  )) {
    const close = token === "}" || token === "]";
    if (close) depth--;
    const indent = "  ".repeat(depth);
    if (prev === "{" || prev === "[" ? !close : close || prev === ",")
      view += "\n" + indent;
    if (token === "{" || token === "[") depth++;
    if (token.startsWith('"')) {
      view += token.replace(/\\(?:r\\n|.)/gu, (s) =>
        s === "\\n" || s === "\\r\\n"
          ? "\n" + indent + "  "
          : s === "\\t"
            ? "  "
            : s,
      );
    } else view += token === ":" ? ": " : token;
    if (depth > 32 || view.length > 512 * 1024) return;
    prev = token;
  }
  return view;
}
export function readableOutput(value: string) {
  if (value.length > 128 * 1024) return printable(value);
  const text = value.replace(/\r\n/g, "\n");
  const body = text.trim();
  let view = jsonView(body);
  if (view !== undefined) {
    if (body.startsWith('"')) view = jsonView(view.trim()) ?? view;
    return printable(view);
  }
  // Keep curl headers and other diagnostic lines verbatim.
  const lines = text.split("\n");
  if (lines.length > 1024) return printable(text);
  let size = 0;
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i]!.trim();
    if (!/^[{[]/.test(line)) continue;
    const formatted = jsonView(line);
    if (formatted === undefined) {
      const rest = jsonView(lines.slice(i).join("\n").trim());
      if (rest !== undefined) lines.splice(i, lines.length - i, rest);
      break;
    }
    lines[i] = formatted;
    size += formatted.length;
    if (size > 512 * 1024) return printable(text);
  }
  return printable(lines.join("\n"));
}
export function executionLog(
  runs: Run[],
  t: Copy,
  active: CurrentTurn,
  raw = false,
) {
  return runs
    .map((run) =>
      [
        toolTitle(run.start, t),
        raw || run.omitted ? printable(run.output) : readableOutput(run.output),
        run.omitted ? msg(t, "reading.outputBeyond2MiBOmitted") : "",
        toolStatus(run, t, active) +
          (run.finish?.detail
            ? " · " + msg(t, "reading.exitCode") + printable(run.finish.detail)
            : ""),
      ]
        .filter(Boolean)
        .join("\n\n"),
    )
    .join("\n\n");
}
export function ToolResult({
  run,
  active,
  expanded,
  change,
}: {
  run: Run;
  active: CurrentTurn;
  expanded?: boolean;
  change?: (open: boolean) => void;
}) {
  const t = useText(),
    { start, finish, omitted } = run;
  const output = useMemo(
    () => (omitted ? printable(run.output) : readableOutput(run.output)),
    [run.output, omitted],
  );
  const status = toolStatus(run, t, active);
  return (
    <details
      data-seq={start.seq}
      open={expanded}
      onToggle={(e) => change?.(e.currentTarget.open)}
    >
      <summary>
        <Icon
          name={
            start.detail === "File read"
              ? "file"
              : start.detail === "File change"
                ? "edit"
                : start.detail === "Search"
                  ? "search"
                  : "terminal"
          }
        />
        <span className="grow cut">{toolTitle(start, t)}</span>
        <small
          className={
            run.interrupted
              ? ""
              : !finish
                ? ""
                : finish.type === "tool.failed" ||
                    (finish.detail && finish.detail !== "0")
                  ? "danger"
                  : "green"
          }
        >
          {status}
          {finish?.detail &&
            " · " + msg(t, "reading.exitCode") + printable(finish.detail)}
        </small>
        <Icon name="right" c="chev" />
      </summary>
      {omitted && (
        <p className="banner">{msg(t, "reading.outputBeyond2MiBOmitted")}</p>
      )}
      {output ? (
        <div className="toolBody">
          <pre className="terminal" tabIndex={0}>
            {output}
          </pre>
          <Tool
            icon="copy"
            label={msg(t, "reading.copyOutput")}
            onClick={() => copyText(printable(run.output), t)}
          />
        </div>
      ) : (
        <p className="small toolBody">{msg(t, "reading.noOutput")}</p>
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
