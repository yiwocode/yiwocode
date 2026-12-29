import { useLayoutEffect, useRef, useState, type RefObject } from "react";
import type { SessionDraft } from "./drafts";
import type { Timeline } from "./replay";

export function selection(input: HTMLTextAreaElement) {
  return {
    start: input.selectionStart,
    end: input.selectionEnd,
    direction: input.selectionDirection,
  };
}

function entries(log: HTMLElement) {
  return log.querySelectorAll<HTMLElement>("[data-item], [data-seq]");
}

export function useReading(
  state: Timeline,
  saved: SessionDraft,
  composer: RefObject<HTMLTextAreaElement | null>,
) {
  const log = useRef<HTMLDivElement>(null);
  const [unread, setUnread] = useState(false);
  const restore = useRef<() => void>(undefined);
  const request = useRef<HTMLElement | null>(null);
  const through = useRef(state.through);
  useLayoutEffect(() => {
    const el = log.current;
    const input = composer.current;
    if (!el) return;
    let width = 0,
      height = 0,
      placed = 0;
    function position() {
      if (!el) return;
      const visible = width > 0 && height > 0;
      width = el.clientWidth;
      height = el.clientHeight;
      // The narrow review page hides the thread. Its zero dimensions are
      // not a signal that the user scrolled to the bottom.
      if (!width || !height) return;
      const { reading, focus } = saved.data;
      const active = document.activeElement;
      if (!visible && (active?.contains(el) || active?.matches(":disabled"))) {
        (focus === "log" || !input || input.disabled ? el : input).focus({
          preventScroll: true,
        });
      }
      const pending =
        request.current?.isConnected && el.contains(request.current);
      if (reading && !pending) {
        // History can arrive after the snapshot, splitting one answer into
        // sections around tool output. Keep the original anchor until then.
        let node: HTMLElement | undefined;
        for (const row of entries(el)) {
          if ((row.dataset.item ?? "") !== reading.item) continue;
          if (row.dataset.seq === reading.seq) {
            node = row;
            break;
          }
          if (reading.item) node ??= row;
        }
        el.scrollTop = node
          ? el.scrollTop +
            node.getBoundingClientRect().top -
            el.getBoundingClientRect().top -
            reading.offset
          : reading.top;
      } else {
        // On a short screen begin a long decision at the requester and
        // scope. Scrolling to the end would reveal Allow before the request.
        const card = el.querySelector<HTMLElement>(".decision:not(.question)");
        el.scrollTop =
          card && card.offsetHeight > height
            ? el.scrollTop +
              card.getBoundingClientRect().top -
              el.getBoundingClientRect().top
            : el.scrollHeight;
      }
      placed = el.scrollTop;
      setUnread(!pending && !!reading && through.current > reading.through);
    }
    // Opening a long tool result may increase the scroll range without
    // firing a scroll event. Pin its heading before the next live update.
    function unfold(event: MouseEvent) {
      const row =
        event.target instanceof Element
          ? event.target
              .closest<HTMLElement>(".trace details:not([open])")
              ?.closest<HTMLElement>("[data-seq]")
          : null;
      if (!el || !row || saved.data.reading) return;
      saved.save({
        reading: {
          item: "",
          seq: row.dataset.seq ?? "",
          offset:
            row.getBoundingClientRect().top - el.getBoundingClientRect().top,
          top: Math.max(0, el.scrollTop),
          through: through.current,
        },
      });
    }
    function scroll() {
      if (
        !el ||
        !width ||
        !height ||
        width !== el.clientWidth ||
        height !== el.clientHeight ||
        placed === el.scrollTop
      )
        return;
      placed = el.scrollTop;
      request.current = null;
      if (el.scrollHeight - placed - height < 16) {
        saved.save({ reading: null });
        setUnread(false);
        return;
      }
      const top = el.getBoundingClientRect().top;
      for (const row of entries(el)) {
        const bounds = row.getBoundingClientRect();
        if (bounds.bottom <= top) continue;
        saved.save({
          reading: {
            item: row.dataset.item ?? "",
            seq: row.dataset.seq ?? "",
            offset: bounds.top - top,
            top: Math.max(0, placed),
            through: saved.data.reading?.through ?? through.current,
          },
        });
        return;
      }
    }
    function caret() {
      // Hiding the thread must not overwrite its selection.
      if (
        width &&
        height &&
        input?.clientWidth &&
        input.value === saved.data.composition.draft &&
        !input.disabled
      ) {
        const next = selection(input),
          old = saved.data.selection;
        if (
          !old ||
          old.start !== next.start ||
          old.end !== next.end ||
          old.direction !== next.direction
        )
          saved.save({ selection: next }, true);
      }
    }
    const onLog = () => saved.save({ focus: "log" });
    const onComposer = () => saved.save({ focus: "composer" });
    const flush = () => {
      scroll();
      caret();
      saved.flush();
    };
    // Restore before any focus event, including on an initially hidden
    // thread. A user can type before the first visible resize callback.
    const range = saved.data.selection;
    if (range && input && !input.disabled)
      input.setSelectionRange(range.start, range.end, range.direction);
    restore.current = position;
    position();
    const observer = new ResizeObserver(position);
    observer.observe(el);
    const body = el.querySelector(".conversation");
    if (body) observer.observe(body);
    const updates = new MutationObserver(() => {
      const content = el.querySelector(".conversation");
      if (content) observer.observe(content);
    });
    updates.observe(el, { childList: true });
    el.addEventListener("scroll", scroll);
    el.addEventListener("click", unfold, true);
    el.addEventListener("focus", onLog);
    input?.addEventListener("focus", onComposer);
    input?.addEventListener("selectionchange", caret);
    input?.addEventListener("blur", caret);
    window.addEventListener("pagehide", flush);
    return () => {
      saved.flush();
      observer.disconnect();
      updates.disconnect();
      el.removeEventListener("scroll", scroll);
      el.removeEventListener("click", unfold, true);
      el.removeEventListener("focus", onLog);
      input?.removeEventListener("focus", onComposer);
      input?.removeEventListener("selectionchange", caret);
      input?.removeEventListener("blur", caret);
      window.removeEventListener("pagehide", flush);
    };
  }, [saved, composer]);
  useLayoutEffect(() => {
    through.current = state.through;
    restore.current?.();
  }, [
    state.through,
    state.activity,
    state.controls.approval,
    state.controls.input?.id,
  ]);
  function focusRequest() {
    const card = log.current?.querySelector<HTMLElement>(".decision");
    if (!card) return;
    request.current = card;
    restore.current?.();
    card.focus({ preventScroll: true });
  }
  function latest() {
    saved.save({ reading: null });
    restore.current?.();
    log.current?.focus({ preventScroll: true });
  }
  return { log, unread, latest, focusRequest };
}
