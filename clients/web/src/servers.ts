import { msg } from "./i18n";
import { destination } from "./api";
import type { Copy } from "./Access";

// A user-approved return address is local to the new tab. Never copy the
// account directory, login, route, session or draft across origins.
export function returnOrigin() {
  const key = "yiwo.return";
  try {
    if (location.hash.startsWith("#return=")) {
      const from = new URLSearchParams(location.hash.slice(1)).get("return");
      history.replaceState(null, "", location.pathname + location.search);
      if (from && destination(from, location.href) === from)
        sessionStorage.setItem(key, from);
    }
    return destination(sessionStorage.getItem(key) ?? "", location.href);
  } catch {
    return null;
  }
}
export function connect(raw: string, t: Copy) {
  const target = destination(raw, location.href);
  if (!target) return;
  if (
    !window.confirm(
      msg(t, "servers.openThisServerInANewTab") +
        "\n" +
        location.origin +
        " → " +
        target,
    )
  )
    return;
  window.open(
    target + "/#return=" + encodeURIComponent(location.origin),
    "_blank",
    "noopener,noreferrer",
  );
}
