"use client";

import { useState } from "react";
import { BookOpen, Check, Copy, KeyRound, Webhook } from "lucide-react";
import { API_BASE_URL, VAULT_PROXY_URL } from "@/lib/api-client";
import { MAGIC_CARDS } from "@/components/public/magic-cards";
import { OpenApiExplorer } from "@/components/public/openapi-explorer";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";

const QUICKSTART_CURL = `# 1. Create a PaymentIntent (Merchant M2M)
curl -sS -X POST "${API_BASE_URL}/v1/payment_intents" \\
  -H "Authorization: Bearer sk_test_demo_secret" \\
  -H "Idempotency-Key: $(uuidgen)" \\
  -H "Content-Type: application/json" \\
  -d '{
    "amount_minor": 4200,
    "currency": "USD",
    "capture_method": "AUTOMATIC",
    "description": "Order #1042"
  }'

# 2. Tokenize Card Directly at Isolated Vault Proxy
curl -sS -X POST "${VAULT_PROXY_URL}/vault/v1/tokens" \\
  -H "Content-Type: application/json" \\
  -d '{
    "pan": "4242424242424242",
    "exp_month": 12,
    "exp_year": 2029,
    "cvv": "424"
  }'`;

const QUICKSTART_TS = `import { apiFetch, vaultTokenize, generateIdempotencyKey } from "@/lib/api-client";

// Step 1: Browser tokenizes directly with vault-proxy (Zero PAN touches Core API)
const token = await vaultTokenize({
  pan: cardPan,
  exp_month: 12,
  exp_year: 2029,
  cvv: cardCvc,
});

// Step 2: Confirm PaymentIntent using opaque vault token + client_secret
const confirmation = await apiFetch(\`/v1/payment_intents/\${intentId}/confirm\`, {
  method: "POST",
  idempotencyKey: generateIdempotencyKey(),
  body: {
    client_secret: clientSecret,
    token_id: token.token_id,
    bin: token.bin,
    last4: token.last4,
    brand: token.brand,
    exp_month: token.exp_month,
    exp_year: token.exp_year,
  },
});`;

const QUICKSTART_RUST = `use reqwest::Client;
use serde_json::json;

pub async fn create_intent(client: &Client, api_key: &str) -> Result<serde_json::Value, reqwest::Error> {
    let idem_key = uuid::Uuid::new_v4().to_string();
    client
        .post(format!("{}/v1/payment_intents", "${API_BASE_URL}"))
        .bearer_auth(api_key)
        .header("Idempotency-Key", idem_key)
        .json(&json!({
            "amount_minor": 4200_i64,
            "currency": "USD",
            "capture_method": "AUTOMATIC",
            "description": "Order #1042"
        }))
        .send()
        .await?
        .json()
        .await
}`;

const WEBHOOK_VERIFICATION_TS = `import crypto from "node:crypto";

export function verifyAegisWebhook(
  rawBody: string,
  signatureHeader: string,
  signingSecret: string
): boolean {
  // Header format: t=<unix_seconds>,v1=<hex_hmac_sha256>
  const parts = Object.fromEntries(
    signatureHeader.split(",").map((kv) => kv.split("=") as [string, string])
  );
  const timestamp = parts["t"];
  const receivedHex = parts["v1"];
  if (!timestamp || !receivedHex) return false;

  // Reject stale timestamps (> 300s skew) to prevent replay attacks
  const ageSeconds = Math.abs(Math.floor(Date.now() / 1000) - Number(timestamp));
  if (!Number.isFinite(ageSeconds) || ageSeconds > 300) return false;

  const signedPayload = \`\${timestamp}.\${rawBody}\`;
  const expectedHex = crypto
    .createHmac("sha256", signingSecret)
    .update(signedPayload, "utf8")
    .digest("hex");

  const expectedBuf = Buffer.from(expectedHex, "hex");
  const receivedBuf = Buffer.from(receivedHex, "hex");
  return (
    expectedBuf.length === receivedBuf.length &&
    crypto.timingSafeEqual(expectedBuf, receivedBuf)
  );
}`;

function CopyButton({ text, label }: { text: string; label: string }) {
  const [copied, setCopied] = useState(false);

  async function onCopy() {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1800);
    } catch {
      // Clipboard unavailable.
    }
  }

  return (
    <Button
      type="button"
      variant="ghost"
      size="xs"
      onClick={() => {
        void onCopy();
      }}
      aria-label={label}
    >
      {copied ? (
        <>
          <Check className="size-3 text-emerald-500" />
          Copied
        </>
      ) : (
        <>
          <Copy className="size-3" />
          Copy
        </>
      )}
    </Button>
  );
}

export default function DocsPage() {
  return (
    <div className="mx-auto max-w-7xl space-y-10 px-4 py-10 sm:px-6 lg:px-8 lg:py-12">
      <div className="max-w-3xl space-y-2">
        <Badge
          variant="outline"
          className="gap-1.5 border-primary/30 bg-primary/10 text-primary"
        >
          <BookOpen className="size-3.5" aria-hidden="true" />
          Developer Documentation
        </Badge>
        <h1 className="text-3xl font-bold tracking-tight text-foreground sm:text-4xl">
          AegisPay API Reference &amp; Integration Guide
        </h1>
        <p className="text-sm text-muted-foreground sm:text-base">
          Idempotent REST endpoints, isolated vault-proxy tokenization,
          HMAC-SHA256 webhook verification, and live OpenAPI 3.1 inspection.
        </p>
      </div>

      {/* Multi-language Quickstart */}
      <Card>
        <CardHeader>
          <div className="flex items-center gap-2">
            <KeyRound className="size-4 text-primary" aria-hidden="true" />
            <CardTitle>PaymentIntent &amp; Tokenization Quickstart</CardTitle>
          </div>
          <CardDescription>
            Every mutating endpoint requires an{" "}
            <code className="font-mono">Idempotency-Key</code> header and
            computes money strictly in integer minor units.
          </CardDescription>
        </CardHeader>
        <CardContent>
          <Tabs defaultValue="curl">
            <TabsList>
              <TabsTrigger value="curl">cURL</TabsTrigger>
              <TabsTrigger value="typescript">TypeScript</TabsTrigger>
              <TabsTrigger value="rust">Rust</TabsTrigger>
            </TabsList>

            <TabsContent value="curl" className="mt-3 space-y-2">
              <div className="flex justify-end">
                <CopyButton text={QUICKSTART_CURL} label="Copy cURL quickstart" />
              </div>
              <pre className="overflow-x-auto rounded-lg border border-border bg-zinc-950 p-4 font-mono text-xs leading-relaxed text-zinc-100">
                <code>{QUICKSTART_CURL}</code>
              </pre>
            </TabsContent>

            <TabsContent value="typescript" className="mt-3 space-y-2">
              <div className="flex justify-end">
                <CopyButton
                  text={QUICKSTART_TS}
                  label="Copy TypeScript quickstart"
                />
              </div>
              <pre className="overflow-x-auto rounded-lg border border-border bg-zinc-950 p-4 font-mono text-xs leading-relaxed text-zinc-100">
                <code>{QUICKSTART_TS}</code>
              </pre>
            </TabsContent>

            <TabsContent value="rust" className="mt-3 space-y-2">
              <div className="flex justify-end">
                <CopyButton text={QUICKSTART_RUST} label="Copy Rust quickstart" />
              </div>
              <pre className="overflow-x-auto rounded-lg border border-border bg-zinc-950 p-4 font-mono text-xs leading-relaxed text-zinc-100">
                <code>{QUICKSTART_RUST}</code>
              </pre>
            </TabsContent>
          </Tabs>
        </CardContent>
      </Card>

      {/* Webhook HMAC-SHA256 Verification */}
      <Card>
        <CardHeader>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <Webhook className="size-4 text-primary" aria-hidden="true" />
              <CardTitle>HMAC-SHA256 Webhook Verification</CardTitle>
            </div>
            <CopyButton
              text={WEBHOOK_VERIFICATION_TS}
              label="Copy webhook verification snippet"
            />
          </div>
          <CardDescription>
            Outgoing webhooks from the transactional outbox include{" "}
            <code className="font-mono">X-Aegis-Signature: t=&lt;ts&gt;,v1=&lt;hex&gt;</code>
            . Always verify using constant-time digest comparison against the raw
            request body.
          </CardDescription>
        </CardHeader>
        <CardContent>
          <pre className="overflow-x-auto rounded-lg border border-border bg-zinc-950 p-4 font-mono text-xs leading-relaxed text-zinc-100">
            <code>{WEBHOOK_VERIFICATION_TS}</code>
          </pre>
        </CardContent>
      </Card>

      {/* Magic Test Cards Reference */}
      <Card>
        <CardHeader>
          <CardTitle>Sandbox Luhn-Valid Magic Test Cards</CardTitle>
          <CardDescription>
            Deterministic PAN triggers implemented in{" "}
            <code className="font-mono">pop-simulator</code> (per ADR-006). Any
            future expiry (<code className="font-mono">12 / 29</code>) and 3-digit
            CVC are valid.
          </CardDescription>
        </CardHeader>
        <CardContent>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>Scenario</TableHead>
                <TableHead>Card Number</TableHead>
                <TableHead>Expected Status</TableHead>
                <TableHead>Behavior</TableHead>
                <TableHead className="text-right">Action</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {MAGIC_CARDS.map((card) => (
                <TableRow key={card.shortId}>
                  <TableCell className="font-medium text-foreground">
                    {card.label}
                  </TableCell>
                  <TableCell className="font-mono text-xs tabular-nums">
                    {card.formattedPan}
                  </TableCell>
                  <TableCell>
                    <Badge variant="outline" className="font-mono text-[11px]">
                      {card.expectedStatus}
                    </Badge>
                  </TableCell>
                  <TableCell className="max-w-md whitespace-normal text-xs text-muted-foreground">
                    {card.description}
                  </TableCell>
                  <TableCell className="text-right">
                    <CopyButton
                      text={card.pan}
                      label={`Copy card ${card.label}`}
                    />
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </CardContent>
      </Card>

      {/* Live OpenAPI 3.1 Explorer */}
      <OpenApiExplorer />
    </div>
  );
}
