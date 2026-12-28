const paths = {
  plus: "M12 5v14M5 12h14",
  x: "m6 6 12 12M18 6 6 18",
  down: "m6 9 6 6 6-6",
  right: "m9 6 6 6-6 6",
  back: "M20 12H4m6-6-6 6 6 6",
  edit: "M12 5H6a2 2 0 0 0-2 2v11a2 2 0 0 0 2 2h11a2 2 0 0 0 2-2v-6M10 14l1-4 8-8 3 3-8 8z",
  search: "M18 10a7.5 7.5 0 1 1-15 0 7.5 7.5 0 1 1 15 0m-2 5.5 5.5 6",
  inbox: "M3 13l4-9h10l4 9v6H3zm0 0h5l2 3h4l2-3h5",
  folder:
    "M3 7V5a1 1 0 0 1 1-1h6l2 3h8a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1z",
  addfolder: "M10 19H4a1 1 0 0 1-1-1V5h7l2 2h9v5M17 13v8m-4-4h8",
  panel: "M4 4h16q1 0 1 1v14q0 1-1 1H4q-1 0-1-1V5q0-1 1-1zm5 0v16",
  split: "M4 4h16q1 0 1 1v14q0 1-1 1H4q-1 0-1-1V5q0-1 1-1zm11 0v16",
  archive: "M3 4h18v4H3zm2 4v12h14V8m-9 5h4",
  more: "M5 12h.01m7 0h.01m7 0h.01",
  clock: "M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0M12 7v5l3 2",
  settings:
    "m10 2-.6 2.5-2 .9L5 4.6 2.7 8.5l2 1.8v3.4l-2 1.8L5 19.4l2.4-.9 2 .9.6 2.6h4l.6-2.6 2-.9 2.4.9 2.3-3.9-2-1.8v-3.4l2-1.8L19 4.6l-2.4.8-2-.9L14 2zm5.5 10a3.5 3.5 0 1 1-7 0 3.5 3.5 0 1 1 7 0",
  sun: "M17 12a5 5 0 1 1-10 0 5 5 0 1 1 10 0M12 2v2m0 16v2M2 12h2m16 0h2M5 5l1 1m12 12 1 1M5 19l1-1M18 6l1-1",
  moon: "M20.5 14A9 9 0 0 1 10 3.5 9 9 0 1 0 20.5 14Z",
  branch:
    "M6 3v12m3 3a3 3 0 1 1-6 0 3 3 0 1 1 6 0M21 6a3 3 0 1 1-6 0 3 3 0 1 1 6 0m-3 3c0 6-7 3-10 7",
  commit: "M2 12h5m10 0h5m-5 0a5 5 0 1 1-10 0 5 5 0 1 1 10 0",
  file: "M6 2h8l5 5v15H5V2zm7 0v6h6M9 12h6m-6 4h5",
  code: "m7 7-5 5 5 5M17 7l5 5-5 5M14 4l-4 16",
  terminal: "m5 6 6 6-6 6m8 0h7",
  monitor: "M3 4h18v13H3zM8 21h8m-4-4v4",
  check: "m4 12 5 5L20 6",
  pass: "M21.5 12a9.5 9.5 0 1 1-19 0 9.5 9.5 0 1 1 19 0M8 12l3 3 5-6",
  up: "M12 20V4m-7 7 7-7 7 7",
  stop: "M6 6h12v12H6z",
  copy: "M8 8h12v13H8zM4 16V3h12",
  retry: "M3 10a9 9 0 1 1 2 8M3 4v6h6",
  quote: "M4 6h6v6l-4 6H4l3-6H4zM14 6h6v6l-4 6h-2l3-6h-3z",
  gauge: "M3 18a10 10 0 1 1 18 0H3m9-4 5-6",
  shield: "M12 2q3 3 8 3v6q0 7-8 11-8-4-8-11V5q5 0 8-3zm-4 9 3 3 5-5",
  attach:
    "m20 11-8 8a5.5 5.5 0 0 1-8-8l8-8a4 4 0 0 1 6 6l-8 8a2.3 2.3 0 0 1-3-3l7-7",
  chat: "M4 4h16v13H9l-5 4z",
  bell: "M4 17h16l-2-4V9a6 6 0 1 0-12 0v4zm6 3q2 3 4 0",
  warn: "M12 3 2 20h20zM12 9v4m0 3v.1",
  history: "M3 11a9 9 0 1 1 2 7M3 4v7h6m3-4v5l4 2",
  list: "M8 6h13M8 12h13M8 18h13M3 6h.2M3 12h.2M3 18h.2",
  diff: "M4 3h16v18H4zM9 9h6m-3-3v6m-3 4h6",
  expand: "M9 3H3v6M15 3h6v6M3 15v6h6m12-6v6h-6",
  pin: "m9 3 11 11M11 5 6 11l-3 1 9 9 1-3 6-6M4 21l4-5",
  keyboard:
    "M2 5h20v14H2zm4 4h.1m4 0h.1m4 0h.1m4 0h.1M6 12h.1m4 0h.1m4 0h.1m4 0h.1M8 16h8",
  swap: "M3 8h17l-4-4M21 16H4l4 4",
  user: "M16 7a4 4 0 1 1-8 0 4 4 0 1 1 8 0M4 21a8 7 0 0 1 16 0",
  cloud: "M7 19h11a4 4 0 0 0 0-8A7 7 0 0 0 4 9a5 5 0 0 0 3 10z",
  spark: "M11 4q1 9 9 9-8 1-9 9-1-8-9-9 8 0 9-9zM19 2v5m-2.5-2.5h5",
  menu: "M4 6h16M4 12h16M4 18h16",
  flag: "M5 22V4q4-2 8 0t7 0v10q-3 2-7 0t-8 0",
};
export const logo = (
  <svg className="mark" aria-hidden="true" viewBox="0 0 32 32">
    <path fill="#242729" d="M4 0h24v4h4v24h-4v4H4v-4H0V4h4z" />
    <path fill="#ff8644" d="M5 3h22v2h2v20h-2v2H5v-2H3V5h2z" />
    <path
      fill="#242729"
      d="M7 8h4v3h3v3h3v4h-3v3h-3v3H7v-5h3v-2h2v-2h-2v-2H7zm10 12h8v4h-8z"
    />
  </svg>
);
export type SymbolName = keyof typeof paths;
export function Icon({ name, c = "" }: { name: SymbolName; c?: string }) {
  return (
    <svg
      className={c}
      aria-hidden="true"
      viewBox="0 0 24 24"
      fill={name === "stop" ? "currentColor" : "none"}
      stroke="currentColor"
      strokeWidth={name === "more" ? 3.6 : 1.7}
      strokeLinejoin="round"
      strokeLinecap="round"
    >
      <path d={paths[name]} />
    </svg>
  );
}
export const down = <Icon name="down" c="chev" />,
  more = <Icon name="right" c="chev" />,
  spacer = <span className="grow" />;
export const providers = [
  "codex",
  "claude",
  "pi",
  "rpi",
  "agy",
  "grok",
  "acp",
] as const;
export function Glyph({
  provider,
  tiny = false,
}: {
  provider: string;
  tiny?: boolean;
}) {
  const i = Math.max(
    0,
    providers.findIndex((p) => p === provider),
  );
  return (
    <span
      className={"glyph" + (tiny ? " tiny" : "")}
      style={
        i
          ? {
              background: [
                "",
                "#c86543",
                "#5b70bc",
                "#287e68",
                "#7451a4",
                "#38373a",
                "#a2545b",
              ][i],
              color: "white",
            }
          : undefined
      }
    >
      <Icon
        name={
          (
            [
              "terminal",
              "spark",
              "code",
              "code",
              "spark",
              "cloud",
              "terminal",
            ] as const
          )[i]!
        }
      />
    </span>
  );
}
