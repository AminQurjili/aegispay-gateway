import { apiFetch } from "@/lib/api-client";
import type {
  AuthUser,
  LoginRequest,
  LoginResponse,
  UserRole,
} from "@/lib/types";

const ADMIN_ROLES: ReadonlySet<UserRole> = new Set([
  "OPS_VIEWER",
  "OPS_RISK",
  "SUPER_ADMIN",
]);

const MERCHANT_ROLES: ReadonlySet<UserRole> = new Set([
  "MERCHANT_OWNER",
  "MERCHANT_FINANCE",
  "MERCHANT_DEV",
]);

export function hasAdminRole(user: AuthUser | null | undefined): boolean {
  return user !== null && user !== undefined && ADMIN_ROLES.has(user.role);
}

export function hasAdminWriteRole(user: AuthUser | null | undefined): boolean {
  return (
    user !== null &&
    user !== undefined &&
    (user.role === "OPS_RISK" || user.role === "SUPER_ADMIN")
  );
}

export function hasMerchantRole(user: AuthUser | null | undefined): boolean {
  return user !== null && user !== undefined && MERCHANT_ROLES.has(user.role);
}

export function getDefaultRouteForRole(role: UserRole): "/admin" | "/dashboard" {
  return ADMIN_ROLES.has(role) ? "/admin" : "/dashboard";
}

export async function getCurrentUser(): Promise<AuthUser> {
  return apiFetch<AuthUser>("/v1/auth/me", { method: "GET" });
}

export async function loginWithCredentials(
  credentials: LoginRequest
): Promise<LoginResponse> {
  return apiFetch<LoginResponse>("/v1/auth/login", {
    method: "POST",
    body: credentials,
    skipIdempotency: true,
  });
}

export async function logoutSession(): Promise<void> {
  await apiFetch<void>("/v1/auth/logout", {
    method: "POST",
    skipIdempotency: true,
  });
}
