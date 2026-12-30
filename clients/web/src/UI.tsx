import { msg, type Copy, translator, languages } from "./i18n";
import {
  createContext,
  useContext,
  useMemo,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
  type MouseEventHandler,
  type KeyboardEventHandler,
} from "react";
import { createPortal } from "react-dom";
import { agentNames, type Provider } from "./native";
import { Icon, type SymbolName } from "./Symbols";
import type { usePresentation } from "./presentation";

export const Locale = createContext<Copy>(translator(languages[0]));
export const useText = () => useContext(Locale);
export const Appearance = createContext<ReturnType<
  typeof usePresentation
> | null>(null);
export function useAgents() {
  const {
    value: { agents, preferred: stored },
  } = useLook();
  const listed = useMemo(
    () =>
      [...new Set(agents)].filter((p): p is Provider =>
        Object.hasOwn(agentNames, p),
      ),
    [agents],
  );
  const selected = listed.find((p) => p === stored?.agent);
  return {
    listed,
    primary: selected ?? listed.at(0),
    preferred: selected ? stored : undefined,
  };
}

export function useLook() {
  const value = useContext(Appearance);
  if (!value) throw new Error("Missing presentation");
  return value;
}
export function useMedia(query: string) {
  const [matches, change] = useState(() => matchMedia(query).matches);
  useEffect(() => {
    const media = matchMedia(query);
    const update = () => change(media.matches);
    update();
    media.addEventListener("change", update);
    return () => media.removeEventListener("change", update);
  }, [query]);
  return matches;
}
export function Tool({
  icon,
  label,
  onClick,
  c = "",
  disabled = false,
}: {
  icon: SymbolName;
  label: string;
  onClick: MouseEventHandler<HTMLButtonElement>;
  c?: string;
  disabled?: boolean;
}) {
  return (
    <button
      type="button"
      className={"ic " + c}
      aria-label={label}
      data-hint={label}
      disabled={disabled}
      onClick={onClick}
    >
      <Icon name={icon} />
    </button>
  );
}
export function Option({
  onHover,
  icon,
  label,
  detail,
  tail,
  active = false,
  disabled = false,
  onClick,
}: {
  onHover?: () => void;
  icon?: SymbolName | undefined;
  label: ReactNode;
  detail?: ReactNode;
  tail?: ReactNode;
  active?: boolean;
  disabled?: boolean | undefined;
  onClick: MouseEventHandler<HTMLButtonElement>;
}) {
  return (
    <button
      type="button"
      onMouseEnter={onHover}
      className={"option" + (active ? " hi" : "")}
      disabled={disabled}
      onClick={onClick}
    >
      {icon && <Icon name={icon} />}
      <span className="grow">
        {label}
        {detail && <small>{detail}</small>}
      </span>
      {tail}
    </button>
  );
}
export function Section({ children }: { children: ReactNode }) {
  return <div className="optTitle">{children}</div>;
}
export const rule = <div className="rule" />;
export const tick = (selected: boolean) =>
  selected ? <Icon name="check" c="accent" /> : null;
export type Anchor =
  HTMLElement | Pick<DOMRect, "left" | "top" | "bottom"> | null;
export function Popup({
  title,
  close,
  children,
  anchor,
  width = 286,
  kind = "modal",
  keys,
  c = "",
  busy = false,
  restore,
}: {
  title: string;
  close: () => void;
  children: ReactNode;
  anchor?: Anchor | undefined;
  width?: number;
  kind?: "menu" | "modal" | "palette";
  keys?: KeyboardEventHandler<HTMLDivElement>;
  c?: string;
  busy?: boolean;
  restore?: HTMLElement | null | undefined;
}) {
  const t = useText(),
    box = useRef<HTMLDivElement>(null);
  const callback = useRef({ busy, close });
  callback.current = { busy, close };
  const layer = document.getElementById("layer")!;
  useLayoutEffect(() => {
    const node = box.current!,
      desk = document.getElementById("desk")!;
    const previous = restore ?? document.activeElement;
    desk.inert = true;
    layer.className = kind === "menu" ? "float" : "";
    function position() {
      node.style.cssText = "";
      if (kind !== "menu") return;
      const r =
        anchor instanceof HTMLElement
          ? anchor.getBoundingClientRect()
          : (anchor ?? {
              top: 80,
              left: 60,
              bottom: 80,
            });
      if (innerWidth <= 650) {
        node.style.left = "8px";
        node.style.bottom = "8px";
      } else {
        node.style.width = width + "px";
        node.style.left =
          Math.max(8, Math.min(r.left, innerWidth - node.offsetWidth - 10)) +
          "px";
        node.style.top =
          Math.max(
            8,
            r.bottom + node.offsetHeight > innerHeight - 10
              ? Math.min(
                  innerHeight - node.offsetHeight - 8,
                  r.top - node.offsetHeight - 5,
                )
              : r.bottom + 4,
          ) + "px";
      }
    }
    const observer = new ResizeObserver(position);
    observer.observe(node);
    position();
    window.addEventListener("resize", position);
    const target =
      node.querySelector<HTMLElement>(
        "[data-first],input:not([type=checkbox]):not([type=file]),textarea,select",
      ) ??
      node.querySelector<HTMLElement>("button:not(:disabled)") ??
      node;
    if (kind === "menu" && innerWidth <= 650 && target.tagName === "INPUT")
      node.focus();
    else target.focus({ preventScroll: true });
    const outside = (event: Event) => {
      if (event.target === layer && !callback.current.busy)
        callback.current.close();
    };
    layer.addEventListener("click", outside);
    return () => {
      window.removeEventListener("resize", position);
      observer.disconnect();
      layer.removeEventListener("click", outside);
      layer.className = "";
      desk.inert = false;
      if (previous instanceof HTMLElement && previous.isConnected)
        previous.focus({ preventScroll: true });
    };
  }, [anchor, width, layer, kind, restore]);
  // Disabling a focused submit button moves focus to the document. Keep
  // Escape and keyboard navigation in the dialog after the request settles.
  useLayoutEffect(() => {
    if (!busy && document.activeElement === document.body)
      box.current?.focus({ preventScroll: true });
  }, [busy]);
  return createPortal(
    <div
      role="dialog"
      ref={box}
      aria-modal="true"
      aria-label={title}
      tabIndex={-1}
      className={(kind === "menu" ? "menu" : "modal stack") + " " + c}
      onKeyDown={(e) => {
        if (e.nativeEvent.isComposing) return;
        keys?.(e);
        if (e.defaultPrevented) return;
        if (e.key === "Escape") {
          e.stopPropagation();
          if (!busy) close();
        }
        if (
          !keys &&
          (e.key === "ArrowUp" || e.key === "ArrowDown") &&
          !(
            e.target instanceof HTMLInputElement ||
            e.target instanceof HTMLTextAreaElement ||
            e.target instanceof HTMLSelectElement
          )
        ) {
          const options = [
            ...e.currentTarget.querySelectorAll<HTMLButtonElement>(
              "button.option:enabled",
            ),
          ].filter((b) => b.offsetWidth);
          if (options.length) {
            e.preventDefault();
            const i = options.indexOf(
              document.activeElement as HTMLButtonElement,
            );
            options[
              i < 0
                ? e.key === "ArrowDown"
                  ? 0
                  : options.length - 1
                : (i + (e.key === "ArrowUp" ? -1 : 1) + options.length) %
                  options.length
            ]?.focus();
          }
        }
        if (
          !keys &&
          e.key === "Enter" &&
          e.target instanceof HTMLInputElement &&
          e.target.type === "text" &&
          !e.target.form
        ) {
          const actions = e.currentTarget.querySelectorAll<HTMLButtonElement>(
            ".actions button.primary:enabled",
          );
          if (actions.length === 1) {
            e.preventDefault();
            actions[0]?.click();
          }
        }
        if (e.key === "Tab") {
          const stops = [
            ...e.currentTarget.querySelectorAll<HTMLElement>(
              "button,input,a[href],select,textarea,[tabindex='0']",
            ),
          ].filter((x) => x.offsetWidth && !x.matches(":disabled"));
          if (
            document.activeElement === (e.shiftKey ? stops[0] : stops.at(-1))
          ) {
            e.preventDefault();
            (e.shiftKey ? stops.at(-1) : stops[0])?.focus();
          }
        }
      }}
    >
      {kind === "modal" ? (
        <>
          <div className="between">
            {title}
            <Tool
              icon="x"
              label={msg(t, "inspector.close")}
              onClick={close}
              disabled={busy}
            />
          </div>
          <div className="content">{children}</div>
        </>
      ) : (
        children
      )}
    </div>,
    layer,
  );
}
let timer: number | undefined;
export function toast(text: string) {
  const el = document.getElementById("notice")!;
  clearTimeout(timer);
  el.textContent = text;
  timer = window.setTimeout(() => (el.textContent = ""), 4000);
}
export function useHints() {
  useEffect(() => {
    const el = document.getElementById("tip")!;
    let task: number | undefined;
    let watch: MutationObserver | undefined;
    function clear() {
      watch?.disconnect();
      watch = undefined;
      clearTimeout(task);
      el.textContent = "";
      el.style.display = "none";
    }
    function hover(e: PointerEvent | FocusEvent) {
      clear();
      const node =
        e.target instanceof Element
          ? e.target.closest<HTMLElement>("[data-hint]")
          : null;
      if (
        !node ||
        ("pointerType" in e
          ? e.pointerType === "touch"
          : !node.matches(".runDetails:focus-visible"))
      )
        return;
      const show = () => {
        if (
          !node.isConnected ||
          !node.dataset.hint ||
          !node.getClientRects().length
        )
          return clear();
        if (el.textContent !== node.dataset.hint)
          el.textContent = node.dataset.hint;
        el.style.display = "block";
        const r = node.getBoundingClientRect();
        el.style.left =
          Math.max(
            6,
            Math.min(
              innerWidth - el.offsetWidth - 6,
              r.left + (r.width - el.offsetWidth) / 2,
            ),
          ) + "px";
        el.style.top =
          (r.bottom + el.offsetHeight + 10 < innerHeight
            ? r.bottom + 6
            : r.top - el.offsetHeight - 6) + "px";
      };
      task = window.setTimeout(() => {
        if (node.matches(".runDetails")) {
          watch = new MutationObserver(() => {
            if (!node.isConnected || el.textContent !== node.dataset.hint)
              show();
          });
          watch.observe(node, {
            attributes: true,
            attributeFilter: ["data-hint"],
          });
          watch.observe(document.getElementById("desk")!, {
            subtree: true,
            childList: true,
          });
        }
        show();
      }, 480);
    }
    document.addEventListener("pointerover", hover);
    document.addEventListener("focusin", hover);
    document.addEventListener("focusout", clear);
    document.addEventListener("pointerout", clear);
    document.addEventListener("pointerdown", clear);
    document.addEventListener("scroll", clear, true);
    document.addEventListener("keydown", clear, true);
    return () => {
      clear();
      document.removeEventListener("pointerover", hover);
      document.removeEventListener("focusin", hover);
      document.removeEventListener("focusout", clear);
      document.removeEventListener("pointerout", clear);
      document.removeEventListener("pointerdown", clear);
      document.removeEventListener("scroll", clear, true);
      document.removeEventListener("keydown", clear, true);
    };
  }, []);
}
