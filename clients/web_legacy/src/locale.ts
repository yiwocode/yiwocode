import type { Copy } from "./Access";

const local = (locale: string) =>
  new Intl.DateTimeFormat(locale, { dateStyle: "short", timeStyle: "medium" });
const clocks = { en: local("en-US"), zh: local("zh-CN") };
export function localTime(value: number | string, t: Copy) {
  return clocks[t("en", "zh") === "zh" ? "zh" : "en"].format(new Date(value));
}

export function errorHint(code: string, t: Copy) {
  switch (code) {
    case "RATE_LIMITED":
      return t("Too many requests. Please wait.", "请求过于频繁，请稍后再试。");
    case "CAPACITY_EXCEEDED":
      return t("Service at capacity. Please wait.", "服务容量已满，请稍候。");
    case "DEVICE_REVOKED":
      return t("This device was signed out.", "此设备已被注销。");
    case "AUTH_REQUIRED":
      return t("Check your sign-in.", "请核对登录信息。");
    case "FORBIDDEN":
      return t("Access denied.", "没有访问权限。");
    case "INVALID_ARGUMENT":
      return t("Check the input.", "请检查输入内容。");
    case "VERSION_UNSUPPORTED":
      return t("Update the client.", "请更新客户端。");
    case "PREVIEW_EXPIRED":
      return t(
        "Selected file changed or unavailable. Remove it and select it again.",
        "所选文件已更改或不可用，请移除后重新选择。",
      );
    case "PAYLOAD_TOO_LARGE":
      return t("Reduce the input size.", "请缩短输入内容。");
    case "UNSUPPORTED_CAPABILITY":
      return t("This operation is unavailable.", "暂不支持此操作。");
    case "SESSION_BUSY":
      return t("The session is busy.", "会话正忙。");
    case "BINDING_CHANGED":
      return t("The session binding changed.", "会话绑定已变更。");
    case "IDEMPOTENCY_CONFLICT":
      return t("Request ID already used.", "请求号已使用。");
    case "PROVIDER_AUTH_REQUIRED":
      return t(
        "Check provider authorization on the host.",
        "请在主机上检查提供方授权。",
      );
    case "PROVIDER_FAILURE":
      return t("Check the provider on the host.", "请在主机上检查提供方状态。");
    case "STORAGE_UNAVAILABLE":
      return t("Storage unavailable.", "存储暂不可用。");
    case "OUTCOME_UNKNOWN":
      return t("Operation outcome unknown.", "操作结果未知。");
    default:
      return "";
  }
}
