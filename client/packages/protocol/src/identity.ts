import type { User } from "./generated/events";

/**
 * Who a user is across deployments: their home's domain and their id there. A record of one of
 * `domain`'s own users is `domain/id`. A record of another deployment's user names its home
 * (`homeDomain`, `homeId`), which is believed only when `domain` is `home`, the viewer's own
 * home, which checked the assertion it was made from: any other deployment could name anyone
 * there, and a block of its record would then hide that person everywhere. Its users from
 * elsewhere are `domain/id` like its own.
 */
export function identityOf(
  user: Pick<User, "id" | "homeDomain" | "homeId">,
  domain: string,
  home: string | null,
): string {
  if (user.homeDomain != null && user.homeId != null && home !== null && domain === home) {
    return `${user.homeDomain}/${user.homeId}`;
  }
  return `${domain}/${user.id}`;
}

/** A deployment the viewer uses, by its domain, and the people blocked there (`blockedIdentities`). */
export interface BlocksAt {
  /** Its name among deployments: the home's, or empty where the home takes no part in federation. */
  domain: string;
  /**
   * Each person blocked there as its record names them; one whose record is not held is named as
   * the deployment's own user, `homeDomain` and `homeId` null.
   */
  blocked: readonly Pick<User, "id" | "homeDomain" | "homeId">[];
}

/**
 * Everyone the viewer blocked on any of `sources`, by `identityOf`, with `home` the domain of the
 * viewer's home. `spec/blocked_identity_vectors.json` holds the GPUI client's alike.
 */
export function blockedIdentities(sources: readonly BlocksAt[], home: string | null): Set<string> {
  const identities = new Set<string>();
  for (const source of sources) {
    for (const person of source.blocked) {
      identities.add(identityOf(person, source.domain, home));
    }
  }
  return identities;
}
