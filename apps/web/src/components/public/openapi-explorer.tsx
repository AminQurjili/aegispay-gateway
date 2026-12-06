"use client";

import { useMemo, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { RefreshCw, Search, ChevronDown, ChevronRight, Globe } from "lucide-react";
import { API_BASE_URL } from "@/lib/api-client";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { cn } from "@/lib/utils";

interface OpenApiResponseSpec {
  description?: string;
}

interface OpenApiOperation {
  summary?: string;
  description?: string;
  tags?: string[];
  operationId?: string;
  responses?: Record<string, OpenApiResponseSpec>;
  security?: Array<Record<string, string[]>>;
}

interface OpenApiDocument {
  openapi?: string;
  info?: {
    title?: string;
    version?: string;
    description?: string;
  };
  paths?: Record<string, Record<string, OpenApiOperation>>;
}

interface EndpointRow {
  id: string;
  method: string;
  path: string;
  tag: string;
  summary: string;
  description: string;
  requiresAuth: boolean;
  responses: Array<{ status: string; description: string }>;
}

const HTTP_METHODS = ["get", "post", "put", "patch", "delete"] as const;

const METHOD_BADGE_CLASSES: Record<string, string> = {
  GET: "border-sky-500/30 bg-sky-500/12 text-sky-700 dark:text-sky-400",
  POST: "border-emerald-500/30 bg-emerald-500/12 text-emerald-700 dark:text-emerald-400",
  PUT: "border-amber-500/30 bg-amber-500/12 text-amber-700 dark:text-amber-400",
  PATCH: "border-amber-500/30 bg-amber-500/12 text-amber-700 dark:text-amber-400",
  DELETE: "border-rose-500/30 bg-rose-500/12 text-rose-700 dark:text-rose-400",
};

async function fetchOpenApiSpec(): Promise<OpenApiDocument> {
  const response = await fetch(`${API_BASE_URL.replace(/\/$/, "")}/openapi.json`, {
    method: "GET",
    headers: { Accept: "application/json" },
  });
  if (!response.ok) {
    throw new Error(`OpenAPI schema returned HTTP ${response.status}`);
  }
  return (await response.json()) as OpenApiDocument;
}

export function OpenApiExplorer() {
  const [search, setSearch] = useState("");
  const [selectedTag, setSelectedTag] = useState<string>("ALL");
  const [expandedId, setExpandedId] = useState<string | null>(null);

  const { data, isLoading, isError, error, refetch, isFetching } = useQuery({
    queryKey: ["public", "openapi"],
    queryFn: fetchOpenApiSpec,
    staleTime: 60_000,
    retry: 1,
  });

  const endpoints = useMemo<EndpointRow[]>(() => {
    if (!data?.paths) {
      return [];
    }

    const rows: EndpointRow[] = [];
    for (const [path, pathItem] of Object.entries(data.paths)) {
      for (const methodKey of HTTP_METHODS) {
        const op = pathItem[methodKey];
        if (!op) {
          continue;
        }
        const method = methodKey.toUpperCase();
        const tag = op.tags?.[0] ?? "General";
        const responseEntries = op.responses
          ? Object.entries(op.responses).map(([status, spec]) => ({
              status,
              description: spec.description ?? "",
            }))
          : [];

        rows.push({
          id: `${method}:${path}`,
          method,
          path,
          tag,
          summary: op.summary ?? op.operationId ?? `${method} ${path}`,
          description: op.description ?? "",
          requiresAuth: Boolean(op.security && op.security.length > 0),
          responses: responseEntries,
        });
      }
    }

    return rows.sort((a, b) => a.path.localeCompare(b.path));
  }, [data]);

  const tags = useMemo(() => {
    const unique = Array.from(new Set(endpoints.map((ep) => ep.tag)));
    return ["ALL", ...unique.sort()];
  }, [endpoints]);

  const filtered = useMemo(() => {
    const query = search.trim().toLowerCase();
    return endpoints.filter((ep) => {
      if (selectedTag !== "ALL" && ep.tag !== selectedTag) {
        return false;
      }
      if (!query) {
        return true;
      }
      return (
        ep.path.toLowerCase().includes(query) ||
        ep.summary.toLowerCase().includes(query) ||
        ep.method.toLowerCase().includes(query) ||
        ep.tag.toLowerCase().includes(query)
      );
    });
  }, [endpoints, search, selectedTag]);

  return (
    <div
      className="space-y-4 rounded-xl border border-border bg-card p-5"
      data-testid="openapi-explorer"
    >
      <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
        <div className="space-y-1">
          <div className="flex items-center gap-2">
            <Globe className="size-4 text-primary" aria-hidden="true" />
            <h3 className="text-base font-semibold text-foreground">
              Live OpenAPI 3.1 Explorer
            </h3>
            {data?.info?.version && (
              <Badge variant="outline" className="font-mono text-xs">
                v{data.info.version}
              </Badge>
            )}
          </div>
          <p className="font-mono text-xs text-muted-foreground">
            Source: {API_BASE_URL}/openapi.json
          </p>
        </div>

        <Button
          type="button"
          variant="outline"
          size="sm"
          onClick={() => {
            void refetch();
          }}
          disabled={isFetching}
        >
          <RefreshCw
            className={cn("size-3.5", isFetching && "animate-spin")}
            aria-hidden="true"
          />
          Reload Schema
        </Button>
      </div>

      {isLoading && (
        <div className="rounded-lg border border-dashed border-border p-8 text-center text-sm text-muted-foreground">
          Fetching live OpenAPI 3.1 specification from Core API...
        </div>
      )}

      {isError && (
        <div className="rounded-lg border border-destructive/30 bg-destructive/5 p-4 text-sm">
          <p className="font-medium text-destructive">
            Could not load live OpenAPI specification
          </p>
          <p className="mt-1 text-xs text-muted-foreground">
            {error instanceof Error ? error.message : "Core API unreachable"}. Make
            sure the Rust API is running at{" "}
            <code className="font-mono">{API_BASE_URL}</code>.
          </p>
        </div>
      )}

      {!isLoading && !isError && (
        <>
          <div className="flex flex-col gap-3 md:flex-row md:items-center md:justify-between">
            <div className="relative flex-1 max-w-sm">
              <Search
                className="pointer-events-none absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground"
                aria-hidden="true"
              />
              <Input
                value={search}
                onChange={(e) => setSearch(e.target.value)}
                placeholder="Filter paths, methods, or tags..."
                aria-label="Filter OpenAPI endpoints"
                className="pl-8"
              />
            </div>

            <div className="flex flex-wrap gap-1.5">
              {tags.map((tag) => (
                <button
                  key={tag}
                  type="button"
                  onClick={() => setSelectedTag(tag)}
                  className={cn(
                    "rounded-md border px-2.5 py-1 text-xs font-medium transition-colors",
                    selectedTag === tag
                      ? "border-primary/40 bg-accent text-accent-foreground"
                      : "border-border bg-background text-muted-foreground hover:bg-muted hover:text-foreground"
                  )}
                >
                  {tag}
                </button>
              ))}
            </div>
          </div>

          <div className="divide-y divide-border rounded-lg border border-border">
            {filtered.length === 0 ? (
              <div className="p-6 text-center text-sm text-muted-foreground">
                No endpoints match your current filter.
              </div>
            ) : (
              filtered.map((ep) => {
                const isExpanded = expandedId === ep.id;
                const badgeClass =
                  METHOD_BADGE_CLASSES[ep.method] ??
                  "border-border bg-muted text-foreground";
                return (
                  <div key={ep.id} className="bg-background/40">
                    <button
                      type="button"
                      onClick={() =>
                        setExpandedId(isExpanded ? null : ep.id)
                      }
                      aria-expanded={isExpanded}
                      className="flex w-full items-center justify-between gap-3 px-3.5 py-2.5 text-left transition-colors hover:bg-muted/50"
                    >
                      <div className="flex min-w-0 items-center gap-2.5">
                        {isExpanded ? (
                          <ChevronDown className="size-4 shrink-0 text-muted-foreground" />
                        ) : (
                          <ChevronRight className="size-4 shrink-0 text-muted-foreground" />
                        )}
                        <span
                          className={cn(
                            "inline-flex w-16 shrink-0 items-center justify-center rounded border px-1.5 py-0.5 font-mono text-[11px] font-semibold",
                            badgeClass
                          )}
                        >
                          {ep.method}
                        </span>
                        <code className="truncate font-mono text-xs text-foreground">
                          {ep.path}
                        </code>
                      </div>

                      <div className="hidden items-center gap-2 sm:flex">
                        <span className="max-w-xs truncate text-xs text-muted-foreground">
                          {ep.summary}
                        </span>
                        <Badge variant="outline" className="text-[10px]">
                          {ep.tag}
                        </Badge>
                      </div>
                    </button>

                    {isExpanded && (
                      <div className="space-y-3 border-t border-border/70 bg-muted/20 px-4 py-3 text-xs">
                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <p className="font-medium text-foreground">
                            {ep.summary}
                          </p>
                          <Badge variant="secondary" className="font-mono text-[10px]">
                            {ep.requiresAuth ? "Auth Required" : "Public / Client Secret"}
                          </Badge>
                        </div>
                        {ep.description && (
                          <p className="text-muted-foreground">{ep.description}</p>
                        )}
                        {ep.responses.length > 0 && (
                          <div className="space-y-1.5">
                            <p className="font-semibold uppercase tracking-wider text-[10px] text-muted-foreground">
                              Declared Responses
                            </p>
                            <div className="grid grid-cols-1 gap-1.5 sm:grid-cols-2">
                              {ep.responses.map((resp) => (
                                <div
                                  key={resp.status}
                                  className="flex items-center gap-2 rounded border border-border/70 bg-background px-2.5 py-1.5"
                                >
                                  <span className="font-mono font-semibold text-primary">
                                    {resp.status}
                                  </span>
                                  <span className="truncate text-muted-foreground">
                                    {resp.description || "Response payload"}
                                  </span>
                                </div>
                              ))}
                            </div>
                          </div>
                        )}
                      </div>
                    )}
                  </div>
                );
              })
            )}
          </div>
        </>
      )}
    </div>
  );
}
