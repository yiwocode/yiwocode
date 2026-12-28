import {
  createContext,
  useContext,
  useEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import type { Copy } from "./Access";
import type { Identity } from "./api";
import { reviewRoute } from "./reviewRoute";
import { snapshot, type Snapshot } from "./sessions";

export const UnreadCount = createContext("");

export const Pane = createContext<{
  secondary: boolean;
  split: boolean;
  open: (sid: string) => void;
  close: () => void;
  swap: () => void;
  navigate: (hash: string) => void;
}>({
  secondary: false,
  split: false,
  open: () => {},
  close: () => {},
  swap: () => {},
  navigate: (hash) => {
    location.hash = hash;
  },
});

export function Icon({ name }: { name: keyof typeof shapes }) {
  return (
    <svg
      aria-hidden="true"
      width="17"
      height="17"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.7"
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <path d={shapes[name]} />
    </svg>
  );
}
const shapes = {
  split: "M3 4h18v16H3zM12 4v16",
  rail: "M3 4h18v16H3zM9 4v16",
  new: "M13 4H5a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2h13a2 2 0 0 0 2-2v-8M9 15l1-4 10-10 3 3L13 14z",
  inbox: "M3 13l4-9h10l4 9v7H3zM3 13h5l2 3h4l2-3h5",
  search: "M17 10a7 7 0 1 1-14 0 7 7 0 0 1 14 0zm-2 5 6 6",
  folder: "M3 5h7l2 3h9v12H3z",
  settings:
    "M9 3l1-1h4l1 3 3 1 3 1 1 4-2 2v2l1 2-3 4-3-1-2 2H9l-1-3-3-1-2-1-1-4 2-2V8L3 6l3-3 3 1zM16 12a4 4 0 1 1-8 0 4 4 0 0 1 8 0",
  send: "M12 21V3m-8 8 8-8 8 8",
  swap: "M3 8h18l-4-4M21 16H3l4 4",
  close: "M6 6l12 12M18 6 6 18",
};
export function PaneButtons({ t, choose }: { t: Copy; choose: () => void }) {
  const pane = useContext(Pane);
  return pane.split ? (
    <>
      <button title={t("Swap panes", "交换窗口")} onClick={pane.swap}>
        <Icon name="swap" />
      </button>
      <button title={t("Close split", "结束分栏")} onClick={pane.close}>
        <Icon name="close" />
      </button>
    </>
  ) : (
    <button
      className="split-open"
      title={t("Split view", "分栏")}
      onClick={choose}
    >
      <Icon name="split" />
    </button>
  );
}

export function Panes({
  room,
  user,
  t,
  render,
  denied,
}: {
  room: Snapshot;
  user: Identity;
  t: Copy;
  render: (
    item: Snapshot,
    secondary: boolean,
    close: () => void,
    hash: string,
  ) => ReactNode;
  denied: (error: unknown, sid: string) => void;
}) {
  const [other, setOther] = useState<Snapshot>();
  const [peerHash, navigatePeer] = useState("");
  const [failed, fail] = useState(false);
  const [reverse, swap] = useState(false);
  const [ratio, resize] = useState(50);
  const generation = useRef(0);
  const host = useRef<HTMLDivElement>(null);
  useEffect(
    () => () => {
      generation.current++;
    },
    [],
  );
  function close() {
    generation.current++;
    setOther(undefined);
    fail(false);
    swap(false);
    host.current
      ?.querySelector<HTMLTextAreaElement>(
        ".conversation:first-child .composer textarea",
      )
      ?.focus();
  }
  async function open(sid: string) {
    if (sid === room.sid || sid === other?.sid) return;
    const version = ++generation.current;
    fail(false);
    try {
      const next = await snapshot(user, sid);
      if (version !== generation.current) return;
      if (!next.native) {
        fail(true);
        return;
      }
      navigatePeer("#session/" + sid);
      setOther(next);
    } catch (error) {
      if (version === generation.current) {
        denied(error, sid);
        fail(true);
      }
    }
  }
  function panel(item: Snapshot, secondary: boolean) {
    return (
      <Pane.Provider
        key={item.sid}
        value={{
          secondary,
          split: !!other,
          open,
          close,
          swap: () => swap(!reverse),
          navigate: (hash) => {
            if (secondary) navigatePeer(hash);
            else location.hash = hash;
          },
        }}
      >
        <article
          className={item.native ? "conversation" : ""}
          data-secondary={secondary}
          onClick={(e) => {
            if (
              !secondary ||
              e.defaultPrevented ||
              e.ctrlKey ||
              e.metaKey ||
              e.shiftKey ||
              e.altKey ||
              !(e.target instanceof Element)
            )
              return;
            const href = e.target.closest("a")?.getAttribute("href");
            if (
              href &&
              (href === "#session/" + item.sid ||
                reviewRoute(href)?.sid === item.sid)
            ) {
              e.preventDefault();
              navigatePeer(href);
            }
          }}
          onFocusCapture={(e) => {
            if (e.target.closest(".session-nav")) return;
            const parent = e.currentTarget.parentElement;
            if (parent) parent.dataset.focused = secondary ? "second" : "first";
          }}
          onKeyDown={(event) => {
            if (
              event.nativeEvent.isComposing ||
              event.nativeEvent.keyCode === 229 ||
              event.repeat ||
              event.defaultPrevented ||
              event.currentTarget.querySelector("dialog[open]")
            )
              return;
            const key = event.key.toLowerCase();
            const shortcut = event.ctrlKey || event.metaKey;
            const selector =
              shortcut && event.shiftKey && key === "m"
                ? ".model-picker"
                : shortcut && !event.shiftKey && key === "k"
                  ? ".operation-search button"
                  : !shortcut && event.altKey && key === "n"
                    ? ".new-chat"
                    : undefined;
            if (!selector) return;
            const button =
              event.currentTarget.querySelector<HTMLElement>(selector);
            if (button) {
              event.preventDefault();
              button.click();
            }
          }}
        >
          {render(item, secondary, close, peerHash)}
        </article>
      </Pane.Provider>
    );
  }
  const adjust = (n: number) => resize(Math.min(65, Math.max(35, n)));
  return (
    <div
      ref={host}
      className="panes"
      data-split={!!other}
      data-reverse={reverse}
      style={{
        gridTemplateColumns: other
          ? ratio + "fr 7px " + (100 - ratio) + "fr"
          : undefined,
      }}
    >
      {panel(room, false)}
      {other && (
        <>
          <div
            className="divider"
            role="separator"
            aria-label={t("Resize panes", "调整分栏")}
            aria-orientation="vertical"
            tabIndex={0}
            aria-valuemin={35}
            aria-valuemax={65}
            aria-valuenow={ratio}
            onKeyDown={(e) => {
              if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
                e.preventDefault();
                adjust(ratio + (e.key === "ArrowLeft" ? -5 : 5));
              }
            }}
            onPointerDown={(e) =>
              e.currentTarget.setPointerCapture(e.pointerId)
            }
            onPointerMove={(e) => {
              if (!e.currentTarget.hasPointerCapture(e.pointerId)) return;
              const box = host.current!.getBoundingClientRect();
              adjust(Math.round((100 * (e.clientX - box.left)) / box.width));
            }}
          />
          {panel(other, true)}
        </>
      )}
      {failed && (
        <button
          className="split-failure"
          role="alert"
          onClick={() => fail(false)}
        >
          {t(
            "Could not open this session beside the current one. Check access. Dismiss",
            "无法并排打开该会话，请检查权限。关闭",
          )}
        </button>
      )}
    </div>
  );
}
