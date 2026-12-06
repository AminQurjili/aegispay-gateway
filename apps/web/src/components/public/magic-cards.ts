export interface MagicCardPreset {
  shortId: string;
  label: string;
  pan: string;
  formattedPan: string;
  brand: "VISA";
  expiry: string;
  cvc: string;
  expectedOutcome: string;
  expectedStatus: "CAPTURED" | "REQUIRES_ACTION" | "UNKNOWN_PENDING_RECON" | "FAILED";
  badgeTone: "emerald" | "sky" | "amber" | "orange" | "rose";
  description: string;
}

export const MAGIC_CARDS: readonly MagicCardPreset[] = [
  {
    shortId: "approve",
    label: "Instant Approve",
    pan: "4242424242424242",
    formattedPan: "4242 4242 4242 4242",
    brand: "VISA",
    expiry: "12 / 29",
    cvc: "424",
    expectedOutcome: "APPR01 • Instant Approval",
    expectedStatus: "CAPTURED",
    badgeTone: "emerald",
    description:
      "Approves immediately on primary PoP (pop_sim_primary) and posts a balanced double-entry journal.",
  },
  {
    shortId: "failover",
    label: "Soft-Decline Failover",
    pan: "4000000000000119",
    formattedPan: "4000 0000 0000 0119",
    brand: "VISA",
    expiry: "12 / 29",
    cvc: "119",
    expectedOutcome: "Primary Soft Decline → Backup Approve",
    expectedStatus: "CAPTURED",
    badgeTone: "sky",
    description:
      "Soft-declines on pop_sim_primary (IssuerUnavailable) and automatically fails over to pop_sim_backup.",
  },
  {
    shortId: "insufficient",
    label: "Hard Decline (Funds)",
    pan: "4000000000000002",
    formattedPan: "4000 0000 0000 0002",
    brand: "VISA",
    expiry: "12 / 29",
    cvc: "002",
    expectedOutcome: "InsufficientFunds",
    expectedStatus: "FAILED",
    badgeTone: "rose",
    description:
      "Triggers canonical InsufficientFunds hard decline without cascading failover.",
  },
  {
    shortId: "fraud",
    label: "Hard Decline (Fraud)",
    pan: "4000000000000341",
    formattedPan: "4000 0000 0000 0341",
    brand: "VISA",
    expiry: "12 / 29",
    cvc: "341",
    expectedOutcome: "SuspectedFraud",
    expectedStatus: "FAILED",
    badgeTone: "rose",
    description:
      "Triggers canonical SuspectedFraud risk decline and transitions intent to terminal FAILED.",
  },
  {
    shortId: "3ds2",
    label: "3DS2 Challenge",
    pan: "4000000000003188",
    formattedPan: "4000 0000 0000 3188",
    brand: "VISA",
    expiry: "12 / 29",
    cvc: "188",
    expectedOutcome: "REQUIRES_ACTION (OTP 123456)",
    expectedStatus: "REQUIRES_ACTION",
    badgeTone: "amber",
    description:
      "Opens simulated ACS 3DS2 challenge modal. Submit OTP 123456 to approve; any other code declines.",
  },
  {
    shortId: "timeout",
    label: "Timeout & Recon",
    pan: "4000000000009995",
    formattedPan: "4000 0000 0000 9995",
    brand: "VISA",
    expiry: "12 / 29",
    cvc: "995",
    expectedOutcome: "UNKNOWN_PENDING_RECON → Auto-Recovered",
    expectedStatus: "UNKNOWN_PENDING_RECON",
    badgeTone: "orange",
    description:
      "Simulates upstream 504 timeout. Enters UNKNOWN_PENDING_RECON safely and auto-resolves via reconciler.",
  },
] as const;
