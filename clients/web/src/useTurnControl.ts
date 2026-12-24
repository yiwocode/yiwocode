import { useCallback, type RefObject } from "react";

type Composer = RefObject<HTMLTextAreaElement | null>;

// A turn can end or lose sync between focus and Enter. Capture the dialog
// chain before removal and stay inside the innermost surviving modal.
export function restoreTurnFocus(composer: Composer, node: HTMLElement) {
  const input = composer.current;
  const dialogs: HTMLDialogElement[] = [];
  for (
    let dialog = node.closest("dialog");
    dialog;
    dialog = dialog.parentElement?.closest("dialog") ?? null
  )
    dialogs.push(dialog);
  queueMicrotask(() => {
    const active = document.activeElement;
    const closing =
      node instanceof HTMLDialogElement && !node.open && node.contains(active);
    if (!input?.isConnected || (active !== document.body && !closing)) return;
    const dialog = dialogs.find((item) => item.isConnected && item.open);
    // Never select a replacement action or an editor where Enter could send.
    if (dialog) dialog.querySelector<HTMLElement>("[data-turn-focus]")?.focus();
    else input.closest<HTMLElement>(".composer")?.focus();
  });
}

export function useTurnControl(
  composer: Composer,
  button?: RefObject<HTMLButtonElement | null>,
) {
  return useCallback(
    (node: HTMLButtonElement | null) => {
      if (!node) return;
      if (button) button.current = node;
      const onBlur = () => {
        if (node.disabled) restoreTurnFocus(composer, node);
      };
      node.addEventListener("blur", onBlur);
      return () => {
        if (button) button.current = null;
        node.removeEventListener("blur", onBlur);
        if (node === document.activeElement) restoreTurnFocus(composer, node);
      };
    },
    [composer, button],
  );
}
