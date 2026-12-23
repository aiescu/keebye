// What an account may do, as both windows read it. The app checks again before
// anything runs.

export interface Plan {
  authenticated: boolean;
  plan_label?: string | null;
  entitlement?: { status: string } | null;
  capabilities?: { aiFactory?: boolean } | null;
  premium_verification_required?: boolean;
}

/** Whether the account has Pro, verified or not. The backend's plan label
 * decides when it sends one ("Pro (dev)" has no Pro entitlement). */
export const isPro = (auth: Plan): boolean => {
  if (!auth.authenticated) return false;
  const label = auth.plan_label?.trim();
  return label ? /^pro\b/i.test(label) : auth.entitlement?.status === "pro";
};

/** Whether tasks may run. An older backend does not say so itself. */
export const mayRunTasks = (auth: Plan): boolean =>
  (auth.capabilities?.aiFactory ?? isPro(auth)) && !auth.premium_verification_required;
