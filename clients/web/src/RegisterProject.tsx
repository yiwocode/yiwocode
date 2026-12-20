import { useRef, useState } from "react";
import type { Copy } from "./Access";

export function RegisterProject({
  t,
  submit,
}: {
  t: Copy;
  submit: (name: string, root: string) => void;
}) {
  const [name, setName] = useState("");
  const [root, setRoot] = useState("");
  const panel = useRef<HTMLDetailsElement>(null);
  return (
    <details ref={panel}>
      <summary>{t("Register project", "登记项目")}</summary>
      <p>
        {t(
          "Administrators only. Enter a directory relative to the allowed root on this service. Only the project name and IDs are shared.",
          "仅管理员可用。请输入服务端允许的根目录下的相对路径。项目列表显示名称和标识，不显示目录。",
        )}
      </p>
      <label>
        {t("Project name", "项目名称")}
        <input
          value={name}
          autoComplete="off"
          maxLength={256}
          onChange={(e) => setName(e.target.value)}
        />
      </label>
      <label>
        {t("Relative directory", "相对目录")}
        <input
          value={root}
          autoComplete="off"
          spellCheck={false}
          maxLength={4096}
          onChange={(e) => setRoot(e.target.value)}
        />
      </label>
      <button
        className="primary"
        disabled={
          !name.trim() ||
          !root.trim() ||
          Array.from(name).length > 128 ||
          new TextEncoder().encode(root).length > 4096
        }
        onClick={() => {
          setRoot("");
          setName("");
          if (panel.current) panel.current.open = false;
          submit(name, root);
        }}
      >
        {t("Confirm registration", "确认登记")}
      </button>
    </details>
  );
}
