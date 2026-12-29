import { msg } from "./i18n";
import { region } from "./i18n";
import type { Copy } from "./Access";

const local = (locale: string) =>
  new Intl.DateTimeFormat(locale, { dateStyle: "short", timeStyle: "medium" });
export function localTime(value: number | string, t: Copy) {
  return local(region(t)).format(new Date(value));
}

export function errorHint(code: string, t: Copy) {
  switch (code) {
    case "RATE_LIMITED":
      return msg(t, "locale.tooManyRequestsPleaseWait");
    case "CAPACITY_EXCEEDED":
      return msg(t, "locale.serviceAtCapacityPleaseWait");
    case "DEVICE_REVOKED":
      return msg(t, "locale.thisDeviceWasSignedOut");
    case "AUTH_REQUIRED":
      return msg(t, "locale.checkYourSignIn");
    case "FORBIDDEN":
      return msg(t, "locale.accessDenied");
    case "INVALID_ARGUMENT":
      return msg(t, "locale.checkTheInput");
    case "VERSION_UNSUPPORTED":
      return msg(t, "locale.updateTheClient");
    case "PREVIEW_EXPIRED":
      return msg(t, "locale.selectedFileChangedOrUnavailableRemoveIt");
    case "PAYLOAD_TOO_LARGE":
      return msg(t, "locale.reduceTheInputSize");
    case "UNSUPPORTED_CAPABILITY":
      return msg(t, "locale.thisOperationIsUnavailable");
    case "SESSION_BUSY":
      return msg(t, "locale.theSessionIsBusy");
    case "BINDING_CHANGED":
      return msg(t, "locale.theSessionBindingChanged");
    case "IDEMPOTENCY_CONFLICT":
      return msg(t, "locale.requestIDAlreadyUsed");
    case "PROVIDER_AUTH_REQUIRED":
      return msg(t, "locale.checkProviderAuthorizationOnTheHost");
    case "PROVIDER_FAILURE":
      return msg(t, "locale.checkTheProviderOnTheHost");
    case "STORAGE_UNAVAILABLE":
      return msg(t, "locale.storageUnavailable");
    case "OUTCOME_UNKNOWN":
      return msg(t, "locale.operationOutcomeUnknown");
    default:
      return "";
  }
}
