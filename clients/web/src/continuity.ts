import { Failure, IdentityChanged } from "./api";
import { draftScope, type Snapshot } from "./sessions";

// A command route can be unavailable while its conversation remains readable.
// Revalidate the exact target before restoring a definitively rejected draft.
export async function reconcileWrite(
  error: unknown,
  previous: Snapshot,
  read: () => Promise<Snapshot>,
) {
  if (
    error instanceof IdentityChanged ||
    (error instanceof Failure && error.status === 401)
  )
    throw error;
  if (error instanceof Failure && [403, 404].includes(error.status)) {
    const next = await read();
    if (
      next.sid !== previous.sid ||
      next.epoch !== previous.epoch ||
      next.bindingId !== previous.bindingId ||
      next.draftReset !== previous.draftReset ||
      next.revision < previous.revision ||
      draftScope(next) !== draftScope(previous)
    )
      return { kind: "changed", next } as const;
  }
  if (
    error instanceof Failure &&
    error.code &&
    [400, 403, 404, 409, 410, 413, 422, 426, 429].includes(error.status)
  )
    return { kind: "refused", error } as const;
  return { kind: "unknown" } as const;
}
