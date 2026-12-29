import { useEffect, useRef, useState } from "react";
import { msg, type Copy } from "./i18n";
import { Option, Tool, tick, useText } from "./UI";
import type { Workspace } from "./sessions";
import * as git from "./git";

type Checkout = Awaited<ReturnType<typeof git.treeStatus>>;
export function directory(space: Workspace) {
  return space.root ?? (space.branch ? "yiwo-" + space.id : undefined);
}
export function workspaceStatus(space: Workspace, t: Copy) {
  return [
    space.busy && msg(t, "pane.workspaceBusy"),
    space.overlap && msg(t, "pane.workspaceOverlap"),
    !space.execute && msg(t, "inspector.readOnly"),
  ]
    .filter(Boolean)
    .join(" · ");
}
export function changes(status: Checkout, t: Copy) {
  const staged = status.staged.length,
    files = status.files.length;
  return staged || files
    ? msg(t, "trees.changes", { staged, files })
    : msg(t, "trees.clean");
}
type Registered = git.Status["list"][number];
export function canManage(
  tree: Registered,
  space?: Workspace,
  status?: Checkout | null,
) {
  return (
    !!space &&
    space.id === tree.workspaceId &&
    space.branch === tree.branch &&
    space.expectedOid === tree.expectedOid &&
    space.gitWrite &&
    !space.busy &&
    status?.branch === tree.branch &&
    status.head === tree.expectedOid &&
    !status.staged.length &&
    !status.files.length
  );
}

export function WorktreeRows({
  target,
  status,
  spaces,
  rootName,
  open,
  edit,
  locked,
}: {
  target: git.Target;
  status: git.Status | null;
  spaces: Workspace[];
  rootName: string;
  open: (space: Workspace) => void;
  edit?: (tree: git.Tree) => void;
  locked?: boolean;
}) {
  const t = useText();
  const ref = useRef<HTMLDivElement>(null);
  const [checks, set] = useState<Map<string, Checkout | null>>(new Map());
  const { user, workspace, project } = target;
  // A Git status read copies the checkout. Read only visible targets, one
  // at a time, and stop when the list changes or closes.
  useEffect(() => {
    const ctl = new AbortController();
    const queue = new Set<string>();
    let reading = false;
    async function drain() {
      if (reading) return;
      reading = true;
      for (const id of queue) {
        queue.delete(id);
        const result = await git
          .treeStatus({ user, project, workspace: id }, ctl.signal)
          .catch(() => null);
        if (ctl.signal.aborted) return;
        set((old) => new Map(old).set(id, result));
      }
      reading = false;
    }
    const observer = new IntersectionObserver((entries) => {
      for (const entry of entries) {
        const id = entry.target.getAttribute("data-checkout")!;
        if (entry.isIntersecting) {
          observer.unobserve(entry.target);
          queue.add(id);
        }
      }
      void drain();
    });
    ref.current
      ?.querySelectorAll("[data-checkout]")
      .forEach((el) => observer.observe(el));
    return () => {
      observer.disconnect();
      ctl.abort();
    };
  }, [user, workspace, project, spaces]);
  return (
    <div ref={ref}>
      {spaces.map((space) => {
        const active = workspace === space.id;
        const state = active ? status : checks.get(space.id);
        const registration = status?.list.find(
          (row) => row.workspaceId === space.id,
        );
        const disabled =
          locked || !registration || !canManage(registration, space, state);
        const detail = [
          directory(space) ?? msg(t, "settings.directoryUnavailable"),
          workspaceStatus(space, t),
          state && !space.branch && state.branch,
          state && state.head?.slice(0, 10),
          state
            ? changes(state, t)
            : msg(t, state === null ? "trees.unknown" : "trees.checking"),
          state &&
            space.branch &&
            (state.head !== space.expectedOid ||
              state.branch !== space.branch) &&
            msg(t, "trees.moved"),
          edit &&
            space.branch &&
            !space.gitWrite &&
            msg(t, "inspector.gitDenied"),
        ]
          .filter(Boolean)
          .join(" · ");
        return (
          <div
            className="row treeTarget"
            key={space.id}
            data-checkout={active ? undefined : space.id}
          >
            <Option
              icon={space.branch ? "branch" : "folder"}
              label={space.branch ?? rootName}
              detail={detail}
              tail={tick(active)}
              onClick={() => open(space)}
            />
            {edit && registration && (
              <>
                <Tool
                  icon="edit"
                  disabled={disabled}
                  label={msg(t, "inspector.renameBranch")}
                  onClick={() =>
                    edit({
                      ...registration,
                      action: "rename",
                      newBranch: registration.branch,
                    })
                  }
                />
                <Tool
                  icon="x"
                  disabled={disabled}
                  label={msg(t, "inspector.removeWorktree")}
                  onClick={() => edit({ ...registration, action: "remove" })}
                />
              </>
            )}
          </div>
        );
      })}
    </div>
  );
}
