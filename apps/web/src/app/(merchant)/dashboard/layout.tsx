import type { ReactNode } from "react";
import { PortalShell } from "@/components/merchant/portal-shell";

export default function MerchantDashboardLayout({
  children,
}: {
  children: ReactNode;
}) {
  return <PortalShell>{children}</PortalShell>;
}
