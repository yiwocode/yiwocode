import { Failure, current, id, request, type Identity } from "./api";
import { check, choices, profile, rows } from "./sessions";

export type Change = {
  alias: string;
  name: string;
  environment: string;
  model: string;
  editRevision: number | null;
};

export async function saveProfile(
  user: Identity,
  project: string,
  change: Change,
) {
  const { alias, editRevision, name, model, environment } = change;
  check(/^mock-[a-z0-9]{1,24}$/.test(alias));
  const saved = profile(
    await request(
      "projects/" + id(project) + "/profiles/" + alias,
      user,
      { name, executable: "mock", model, environment },
      crypto.randomUUID(),
      { editRevision },
    ),
  );
  check(
    saved.id === alias &&
      saved.edit?.editRevision === (editRevision ?? 0) + 1 &&
      saved.name === name &&
      saved.model === model &&
      saved.edit.environment === environment,
  );
}

function login(value: unknown) {
  check(
    value === "signedIn" ||
      value === "signedOut" ||
      value === "notRequired" ||
      value === "unknown",
  );
  return value;
}

export async function catalog(user: Identity, project: string) {
  const result = await choices(user, project);
  if (!result.profiles.length) return { ...result, diagnostics: null };
  try {
    const data = await request(
      "projects/" + id(project) + "/profiles/discovery",
      user,
    );
    const reports = rows(data.items);
    check(reports.length === result.profiles.length && reports.length <= 34);
    const diagnostics = reports.map((r, index) => {
      const p = result.profiles[index];
      check(
        p && r.id === p.id && r.revision === p.revision && r.fixture === true,
      );
      const state = login(r.login);
      check(
        r.version === null || r.version === "1.0.0" || r.version === "2.0.0",
      );
      check(r.model === p.model || (p.id === "rpi-probe" && r.model === null));
      check(
        r.remedy === p.remedy ||
          (p.id === "rpi-probe" && r.remedy === "verifyLoginOnHost"),
      );
      const quota = r.quota;
      let remaining: number | null = null;
      let account: string | null = null;
      if (state === "signedIn") {
        check(
          r.account === "fixture-user" &&
            quota &&
            typeof quota === "object" &&
            "remaining" in quota &&
            quota.remaining === 5 &&
            "unit" in quota &&
            quota.unit === "requests",
        );
        account = r.account;
        remaining = quota.remaining;
      } else check(r.account === null && quota === null);
      return {
        id: p.id,
        version: r.version,
        login: state,
        account,
        remaining,
        model: p.model,
        remedy: p.id === "rpi-probe" ? "verifyLoginOnHost" : p.remedy,
      };
    });
    return { ...result, diagnostics };
  } catch (error) {
    if (!(error instanceof Failure) || error.status !== 403) throw error;
    await current(user);
    // Discard any earlier admin projection if access narrowed mid-load.
    const member = await choices(user, project);
    return {
      ...member,
      profiles: member.profiles.map((p) => ({ ...p, edit: null })),
      diagnostics: null,
    };
  }
}
export type Catalog = Awaited<ReturnType<typeof catalog>>;

export type TurnOptions = { model?: string; reasoning?: string };
export async function preview(
  user: Identity,
  sid: string,
  overrides: TurnOptions,
) {
  const data = await request("sessions/" + id(sid) + "/parameters", user, {
    overrides,
  });
  check(
    (data.model === "compact" || data.model === "deterministic") &&
      (data.reasoning === "high" || data.reasoning === "low") &&
      typeof data.restartRequired === "boolean" &&
      Array.isArray(data.restartFields) &&
      data.restartFields.length === 1 &&
      data.restartFields[0] === "model" &&
      (!overrides.model || data.model === overrides.model) &&
      (!overrides.reasoning || data.reasoning === overrides.reasoning),
  );
  return {
    model: data.model,
    reasoning: data.reasoning,
    restart: data.restartRequired,
  };
}
