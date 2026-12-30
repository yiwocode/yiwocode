import type { ReactNode } from "react";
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
const grokMark =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAQAAAAAYLlVAAAEtElEQVR42u2YXWgcVRTHf3dmNgltmrSamppQoYFWk/gBqVXStGLRFFMqRS0U0UqhNipFiWgUxBetprSI9UUMVmIEPwnWjxRFUNGU2iCUYKDBYKWSIC0WamNps5udmevDnL07uzv52JA0L3vmZWbvnfO/53/O+d87CwUrWMEKVrCCLbCpBcS2UCi1IEFbKDz01WfAwsLHl6eVrOVOdRVjduXpWtaxiSZupnz+GciEruceNrOO6+T5Mv3zS7gjdzGa6OAkLlqucX7kaWrmEzrg1uEuDvG7AdZoBniZuvnqQoWNLfe3s58hAfXQaM5zmLuxZKYjd3MInqL8Bto4IdATAt7PU1TK+CTQKuOyTCQzI90W1y18wn8SdRyN5gofs0nm2djRtNvEIn+dSY5siaeK5xg0cSfQaM5ygNUmbhUtxQooYx/NjAEWoIEE+/kWhTLCEQ3uo4EG9rCDZYCPJ8n4k04+4DxgA950O8JS3s6oVY3mdWwwmc0FD2wzX0mek7gk0WiGeJLSqfIdvSltYQRNAhcPFw/Nz6yJTIUtbz1Enyw2iSfgw7RSMjnpU9dwFb2htkmi+ZedkZWh2MGvMtfFF5EZ4RkW5VE/kXG1MyHgWtx2sRILJdsJwIP0y7iLxsVHc5FXuGb24On9ChoZEre+LOQRwJEF3stPAu6hTexdrMqf9mhzgDK6TCn2UAPSprfyudDuhRjqYwMAxXOlbUGku7jMKNvNL8t5k7jkPL2IczwBQFFWb8yBpsONVBrXuxkNxZyqkW6qTKOu5QCVc5OEcCw20MAPAuqHYj/N/VI3UMEhEmj+4j45BcwJC0VACa+SMJWe5qCTpVKYS3icMyLA08tXHv0AsJGBDOKDrhhlm+TdQVHHBTTj+IabyeQrz06I8RpeiHiNh4/mCNcDxaGZK/gSjR+Srws8OvuSDArwFk6EnKYcT9Bmar6Oj9hgyH4+R77epXQ2qQiob+WScZeG/4P1Jqq9XEKToF1OfdDIKVMrgTwNcod8gORF/WLez8h7yt3XVAAxLGroCbViL9VASUi+XDOa4Nl8UuEA9Qxk5D21MXWYw4fNp2gSIsRJNH+z1RTdLi6apQVvfsGKmahDkPkHQq+nmy7OTsChCIcYRZTzhjCTjvcgjpRmLcdNPwQLHKFlOnUINqEXs6gPlnKWjaGqT9l6BqUrUmDHqZV5DgezUqHpiFYHJfA+Fu/Qio8KUeXiMMQ2TlNCnJvYgi9R2Iyxmr2UmNkuDmO00Y3CxmUrnVTjYsuhzuIYexg2h7gsyV3M0azMBys/RoWsu5l/co5sLi4uSYk0tS2XSUlW05ulDqnDjZ0Nv5xfjJCG4Y+yCIgR44Uc8MzLCzXfKRrNFtZOMksd3mNJOBUKqOQ7biOekR9NjB4exsPGo5ztJLLSk64en2YeA1wUGpcSxnmJtwAbjyYOU4uHRuHjU8xv7OZk2kED5yJj+lA+T2ZmQfOFrz7qsYgB5XTneN9HWSBQimZWcQU7ozAUcT6T6GbyiaLxWEMjWmZpPJYxzPeAhQe0UIkvox42pXzDGVR2Oc7+/yN7mv8IphyMHvamXt0kShI2P/RNlctgvv4LVrCCFaxgBZsv+x+Ub31emvra9AAAAABJRU5ErkJggg==";
const openAiPath =
  "M22.2819 9.8211a5.9847 5.9847 0 0 0-.5157-4.9108 6.0462 6.0462 0 0 0-6.5098-2.9A6.0651 6.0651 0 0 0 4.9807 4.1818a5.9847 5.9847 0 0 0-3.9977 2.9 6.0462 6.0462 0 0 0 .7427 7.0966 5.98 5.98 0 0 0 .511 4.9107 6.051 6.051 0 0 0 6.5146 2.9001A5.9847 5.9847 0 0 0 13.2599 24a6.0557 6.0557 0 0 0 5.7718-4.2058 5.9894 5.9894 0 0 0 3.9977-2.9001 6.0557 6.0557 0 0 0-.7475-7.0729zm-9.022 12.6081a4.4755 4.4755 0 0 1-2.8764-1.0408l.1419-.0804 4.7783-2.7582a.7948.7948 0 0 0 .3927-.6813v-6.7369l2.02 1.1686a.071.071 0 0 1 .038.052v5.5826a4.504 4.504 0 0 1-4.4945 4.4944zm-9.6607-4.1254a4.4708 4.4708 0 0 1-.5346-3.0137l.142.0852 4.783 2.7582a.7712.7712 0 0 0 .7806 0l5.8428-3.3685v2.3324a.0804.0804 0 0 1-.0332.0615L9.74 19.9502a4.4992 4.4992 0 0 1-6.1408-1.6464zM2.3408 7.8956a4.485 4.485 0 0 1 2.3655-1.9728V11.6a.7664.7664 0 0 0 .3879.6765l5.8144 3.3543-2.0201 1.1685a.0757.0757 0 0 1-.071 0l-4.8303-2.7865A4.504 4.504 0 0 1 2.3408 7.872zm16.5963 3.8558L13.1038 8.364 15.1192 7.2a.0757.0757 0 0 1 .071 0l4.8303 2.7913a4.4944 4.4944 0 0 1-.6765 8.1042v-5.6772a.79.79 0 0 0-.407-.667zm2.0107-3.0231l-.142-.0852-4.7735-2.7818a.7759.7759 0 0 0-.7854 0L9.409 9.2297V6.8974a.0662.0662 0 0 1 .0284-.0615l4.8303-2.7866a4.4992 4.4992 0 0 1 6.6802 4.66zM8.3065 12.863l-2.02-1.1638a.0804.0804 0 0 1-.038-.0567V6.0742a4.4992 4.4992 0 0 1 7.3757-3.4537l-.142.0805L8.704 5.459a.7948.7948 0 0 0-.3927.6813zm1.0976-2.3654l2.602-1.4998 2.6069 1.4998v2.9994l-2.5974 1.4997-2.6067-1.4997Z";
const claudePath =
  "m4.7144 15.9555 4.7174-2.6471.079-.2307-.079-.1275h-.2307l-.7893-.0486-2.6956-.0729-2.3375-.0971-2.2646-.1214-.5707-.1215-.5343-.7042.0546-.3522.4797-.3218.686.0608 1.5179.1032 2.2767.1578 1.6514.0972 2.4468.255h.3886l.0546-.1579-.1336-.0971-.1032-.0972L6.973 9.8356l-2.55-1.6879-1.3356-.9714-.7225-.4918-.3643-.4614-.1578-1.0078.6557-.7225.8803.0607.2246.0607.8925.686 1.9064 1.4754 2.4893 1.8336.3643.3035.1457-.1032.0182-.0728-.164-.2733-1.3539-2.4467-1.445-2.4893-.6435-1.032-.17-.6194c-.0607-.255-.1032-.4674-.1032-.7285L6.287.1335 6.6997 0l.9957.1336.419.3642.6192 1.4147 1.0018 2.2282 1.5543 3.0296.4553.8985.2429.8318.091.255h.1579v-.1457l.1275-1.706.2368-2.0947.2307-2.6957.0789-.7589.3764-.9107.7468-.4918.5828.2793.4797.686-.0668.4433-.2853 1.8517-.5586 2.9021-.3643 1.9429h.2125l.2429-.2429.9835-1.3053 1.6514-2.0643.7286-.8196.85-.9046.5464-.4311h1.0321l.759 1.1293-.34 1.1657-1.0625 1.3478-.8804 1.1414-1.2628 1.7-.7893 1.36.0729.1093.1882-.0183 2.8535-.607 1.5421-.2794 1.8396-.3157.8318.3886.091.3946-.3278.8075-1.967.4857-2.3072.4614-3.4364.8136-.0425.0304.0486.0607 1.5482.1457.6618.0364h1.621l3.0175.2247.7892.522.4736.6376-.079.4857-1.2142.6193-1.6393-.3886-3.825-.9107-1.3113-.3279h-.1822v.1093l1.0929 1.0686 2.0035 1.8092 2.5075 2.3314.1275.5768-.3218.4554-.34-.0486-2.2039-1.6575-.85-.7468-1.9246-1.621h-.1275v.17l.4432.6496 2.3436 3.5214.1214 1.0807-.17.3521-.6071.2125-.6679-.1214-1.3721-1.9246L14.38 17.959l-1.1414-1.9428-.1397.079-.674 7.2552-.3156.3703-.7286.2793-.6071-.4614-.3218-.7468.3218-1.4753.3886-1.9246.3157-1.53.2853-1.9004.17-.6314-.0121-.0425-.1397.0182-1.4328 1.9672-2.1796 2.9446-1.7243 1.8456-.4128.164-.7164-.3704.0667-.6618.4008-.5889 2.386-3.0357 1.4389-1.882.929-1.0868-.0062-.1579h-.0546l-6.3385 4.1164-1.1293.1457-.4857-.4554.0608-.7467.2307-.2429 1.9064-1.3114Z";
const agyPath =
  "M89.6992 93.695C94.3659 97.195 101.366 94.8617 94.9492 88.445C75.6992 69.7783 79.7825 18.445 55.8659 18.445C31.9492 18.445 36.0325 69.7783 16.7825 88.445C9.78251 95.445 17.3658 97.195 22.0325 93.695C40.1159 81.445 38.9492 59.8617 55.8659 59.8617C72.7825 59.8617 71.6159 81.445 89.6992 93.695Z";
const acpPath =
  "M130.75.385c5.428 0 10.297 2.81 13.011 7.511l14.214 24.618-.013-.005c2.599 4.504 2.707 9.932.28 14.513-2.618 4.944-7.862 8.015-13.679 8.015h-31.811c-.452 0-.873-.242-1.103-.637a1.268 1.268 0 0 1 0-1.274l3.919-6.78c.223-.394.65-.636 1.102-.636h28.288a5.622 5.622 0 0 0 4.925-2.849 5.615 5.615 0 0 0 0-5.69l-14.214-24.617a5.621 5.621 0 0 0-4.925-2.848 5.621 5.621 0 0 0-4.925 2.848l-14.214 24.618a6.267 6.267 0 0 0-.319.643.998.998 0 0 1-.069.14L101.724 54.4l-.823 1.313-2.529 4.39a1.27 1.27 0 0 1-1.103.636h-7.83c-.452 0-.873-.242-1.102-.637-.23-.394-.23-.879 0-1.274l2.188-3.791H66.803c-3.32 0-6.454-1.122-8.818-3.167a17.141 17.141 0 0 1-3.394-3.96 1.261 1.261 0 0 1-.091-.137L34.2 12.573a5.622 5.622 0 0 0-4.925-2.849 5.621 5.621 0 0 0-4.924 2.85L10.137 37.19a5.615 5.615 0 0 0 0 5.69 5.63 5.63 0 0 0 4.925 2.841h29.862a1.276 1.276 0 0 1 1.102 1.912l-3.912 6.778a1.27 1.27 0 0 1-1.102.638H14.495c-3.32 0-6.454-1.128-8.817-3.173-5.906-5.104-7.36-12.883-3.62-19.363L16.267 7.89C18.872 3.385 23.517.583 28.697.39c.184-.006.356-.006.534-.006 5.378 0 10.45 3.007 13.246 7.85l12.986 22.372L68.58 7.891C71.186 3.385 75.83.582 81.01.39c.185-.006.358-.006.536-.006 4.453 0 8.71 2.039 11.672 5.588.337.407.388.98.127 1.446l-3.765 6.6a1.268 1.268 0 0 1-2.205.006l-.847-1.465a5.623 5.623 0 0 0-4.926-2.848 5.622 5.622 0 0 0-4.924 2.848L62.464 37.18a5.614 5.614 0 0 0 0 5.689 5.628 5.628 0 0 0 4.925 2.842H95.91L117.76 7.87c2.714-4.683 7.575-7.486 12.99-7.486Z";
const known = new Set<string>(providers);
export function Glyph({
  provider,
  tiny = false,
}: {
  provider: string;
  tiny?: boolean;
}) {
  const kind = known.has(provider) ? provider : "other";
  let mark: ReactNode;
  switch (kind) {
    case "codex":
      mark = (
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <path fill="currentColor" d={openAiPath} />
        </svg>
      );
      break;
    case "claude":
      mark = (
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <path fill="currentColor" d={claudePath} />
        </svg>
      );
      break;
    case "pi":
      mark = (
        <svg viewBox="0 0 560 560" aria-hidden="true">
          <path fill="#f1be58" d="M560 560H420V280H560V560Z" />
          <path fill="#f08f88" d="M420 0V280H280V140H0V0H420Z" />
          <path fill="#4d9abf" d="M140 560H0V140H140V280H280V420H140V560Z" />
        </svg>
      );
      break;
    case "rpi":
      mark = null;
      break;
    case "agy":
      mark = (
        <svg viewBox="0 0 136 136" aria-hidden="true">
          <path transform="translate(12 10)" fill="#3186FF" d={agyPath} />
        </svg>
      );
      break;
    case "grok":
      mark = <img src={grokMark} alt="" aria-hidden="true" />;
      break;
    case "acp":
      mark = (
        <svg viewBox="0 0 160 61" aria-hidden="true">
          <path fill="currentColor" d={acpPath} />
        </svg>
      );
      break;
    default:
      mark = <Icon name="terminal" />;
  }
  return (
    <span
      className={"glyph " + kind + (tiny ? " tiny" : "")}
      aria-hidden="true"
    >
      {mark}
    </span>
  );
}

export function Avatar({
  name,
  small = false,
}: {
  name: string;
  small?: boolean;
}) {
  return (
    <span
      className={"avatar" + (small ? " mini" : "")}
      data-initial={Array.from(name)[0]?.toUpperCase() ?? ""}
      aria-hidden="true"
    />
  );
}
