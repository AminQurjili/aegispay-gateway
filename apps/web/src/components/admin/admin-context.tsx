"use client";

import { createContext, useContext } from "react";
import type { AuthUser } from "@/lib/types";

export interface AdminContextValue {
  user: AuthUser;
  canWrite: boolean;
}

const AdminContext = createContext<AdminContextValue | null>(null);

export function AdminContextProvider({
  value,
  children,
}: {
  value: AdminContextValue;
  children: React.ReactNode;
}) {
  return (
    <AdminContext.Provider value={value}>{children}</AdminContext.Provider>
  );
}

export function useAdminContext(): AdminContextValue {
  const ctx = useContext(AdminContext);
  if (!ctx) {
    throw new Error("useAdminContext must be used inside AdminShell");
  }
  return ctx;
}
