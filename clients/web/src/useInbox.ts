import { msg } from "./i18n";
import { useEffect, useRef, useState } from "react";
import { type Identity } from "./api";
import { list, type Alert } from "./notifications";
import { useText } from "./UI";

type Mode = "off" | "requesting" | "enabled" | "blocked";

// Permission in the browser does not constitute opt-in for this account or tab.
export function useInbox(user: Identity, open: () => void, showing: boolean) {
  const t = useText();
  const [mode, change] = useState<Mode>("off");
  const [alerts, badge] = useState<Alert[]>([]);
  const follow = useRef(open);
  follow.current = open;
  async function toggle() {
    if (mode === "enabled") return change("off");
    if (mode === "requesting") return;
    change("requesting");
    try {
      change(
        typeof Notification !== "undefined" &&
          (await Notification.requestPermission()) === "granted"
          ? "enabled"
          : "blocked",
      );
    } catch {
      change("blocked");
    }
  }
  const title = msg(t, "useinbox.yiwocodeNewActivity");
  useEffect(() => {
    const ctl = new AbortController();
    let previous: Set<string> | undefined;
    let active: Notification | undefined;
    let timer: number;
    async function poll() {
      try {
        const { items } = await list(user, null, ctl.signal);
        if (ctl.signal.aborted) return;
        const unread = items.filter((item) => !item.read);
        badge(unread);
        if (
          mode === "enabled" &&
          previous &&
          unread.some((item) => !previous?.has(item.id))
        ) {
          try {
            if (Notification.permission !== "granted") return change("blocked");
            active?.close();
            const notice = new Notification(title);
            active = notice;
            notice.onclick = () => {
              if (!ctl.signal.aborted && active === notice) {
                window.focus();
                follow.current();
              }
              notice.close();
            };
          } catch {
            change("blocked");
          }
        }
        previous = new Set(items.map((item) => item.id));
      } catch {
        if (!ctl.signal.aborted) badge([]);
      } finally {
        if (!ctl.signal.aborted)
          timer = window.setTimeout(poll, mode === "enabled" ? 2000 : 6000);
      }
    }
    if (mode !== "requesting" && (!showing || mode === "enabled")) void poll();
    return () => {
      ctl.abort();
      clearTimeout(timer);
      active?.close();
    };
  }, [user, mode, title, showing]);
  return { mode, alerts, toggle, badge };
}
