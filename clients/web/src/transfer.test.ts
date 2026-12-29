import { expect, test } from "vitest";
import { blank, fields } from "./transfer";
import { authenticator } from "./Access";

test("a preview cannot be posted with malformed paths or an oversized full selection", () => {
  expect(fields(blank)).toEqual({ mode: "Summary" });
  for (const references of [
    "../x",
    "/absolute",
    "dir//x",
    "CON",
    "a\\na",
    "x\\ny\\r",
  ]) {
    expect(() => fields({ ...blank, references })).toThrow();
  }
  const selection = Array.from({ length: 20 }, (_, i) => String(i));
  expect(fields({ ...blank, mode: "Full", selection }).selection).toHaveLength(
    20,
  );
  expect(() =>
    fields({ ...blank, mode: "Full", selection: [...selection, "extra"] }),
  ).toThrow();
});
test("authenticator links only use an unambiguous local TOTP enrollment", () => {
  const link = "otpauth://totp/YiwoCode:test?secret=EXAMPLE&issuer=YiwoCode";
  expect(authenticator(link)).toEqual({ uri: link, secret: "EXAMPLE" });
  for (const input of [
    link.replace("otpauth", "https"),
    link.replace("totp", "hotp"),
    link + "&secret=SECOND",
    link + "&redirect=elsewhere",
  ]) {
    expect(() => authenticator(input)).toThrow();
  }
});
