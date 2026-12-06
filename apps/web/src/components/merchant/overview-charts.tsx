"use client";

import { useState } from "react";
import {
  Area,
  AreaChart,
  Bar,
  BarChart,
  CartesianGrid,
  Cell,
  XAxis,
  YAxis,
} from "recharts";
import { CheckCircle2 } from "lucide-react";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import {
  ChartContainer,
  ChartTooltip,
  ChartTooltipContent,
  type ChartConfig,
} from "@/components/ui/chart";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { formatMinorUnits } from "@/lib/money";
import type { DeclineBreakdown, TimeSeriesPoint } from "@/lib/types";

interface OverviewChartsProps {
  currency: string;
  timeSeries: TimeSeriesPoint[];
  declineReasons: DeclineBreakdown[];
}

const trendChartConfig = {
  gross_volume_minor: {
    label: "Gross Volume",
    color: "var(--chart-1)",
  },
  auth_rate_pct: {
    label: "Auth Rate %",
    color: "var(--chart-2)",
  },
} satisfies ChartConfig;

const declineChartConfig = {
  count: {
    label: "Declines",
    color: "var(--chart-5)",
  },
} satisfies ChartConfig;

const DECLINE_COLORS = [
  "var(--chart-5)",
  "var(--chart-3)",
  "var(--chart-4)",
  "var(--chart-2)",
];

export function OverviewCharts({
  currency,
  timeSeries,
  declineReasons,
}: OverviewChartsProps) {
  const [metric, setMetric] = useState<"volume" | "auth_rate">("volume");

  return (
    <div className="grid gap-4 lg:grid-cols-3">
      {/* Volume & Auth Rate Trend */}
      <Card className="lg:col-span-2">
        <CardHeader className="flex flex-col gap-2 sm:flex-row sm:items-center sm:justify-between">
          <div>
            <CardTitle>Volume &amp; Auth Rate Trend</CardTitle>
            <CardDescription>
              Daily authorized &amp; captured gross volume ({currency}) and
              approval ratio
            </CardDescription>
          </div>
          <Tabs
            value={metric}
            onValueChange={(v) =>
              setMetric(v === "auth_rate" ? "auth_rate" : "volume")
            }
          >
            <TabsList>
              <TabsTrigger value="volume">Gross Volume</TabsTrigger>
              <TabsTrigger value="auth_rate">Auth Rate %</TabsTrigger>
            </TabsList>
          </Tabs>
        </CardHeader>
        <CardContent>
          {timeSeries.length === 0 ? (
            <div className="flex h-64 items-center justify-center rounded-lg border border-dashed text-sm text-muted-foreground">
              No payment volume history recorded yet.
            </div>
          ) : (
            <ChartContainer
              config={trendChartConfig}
              className="h-64 w-full"
              data-testid="overview-trend-chart"
            >
              <AreaChart
                data={timeSeries}
                margin={{ top: 10, right: 12, left: 8, bottom: 0 }}
              >
                <defs>
                  <linearGradient
                    id="aegisVolumeGrad"
                    x1="0"
                    y1="0"
                    x2="0"
                    y2="1"
                  >
                    <stop
                      offset="5%"
                      stopColor="var(--chart-1)"
                      stopOpacity={0.35}
                    />
                    <stop
                      offset="95%"
                      stopColor="var(--chart-1)"
                      stopOpacity={0.02}
                    />
                  </linearGradient>
                  <linearGradient
                    id="aegisAuthRateGrad"
                    x1="0"
                    y1="0"
                    x2="0"
                    y2="1"
                  >
                    <stop
                      offset="5%"
                      stopColor="var(--chart-2)"
                      stopOpacity={0.35}
                    />
                    <stop
                      offset="95%"
                      stopColor="var(--chart-2)"
                      stopOpacity={0.02}
                    />
                  </linearGradient>
                </defs>
                <CartesianGrid vertical={false} strokeDasharray="3 3" />
                <XAxis
                  dataKey="bucket"
                  tickLine={false}
                  axisLine={false}
                  tickMargin={8}
                />
                <YAxis
                  tickLine={false}
                  axisLine={false}
                  width={metric === "volume" ? 80 : 48}
                  domain={metric === "auth_rate" ? [0, 100] : undefined}
                  tickFormatter={(value: number) =>
                    metric === "volume"
                      ? formatMinorUnits(Math.round(value), currency)
                      : `${value}%`
                  }
                />
                <ChartTooltip
                  content={
                    <ChartTooltipContent
                      formatter={(value) => {
                        const num =
                          typeof value === "number" ? value : Number(value);
                        if (metric === "volume") {
                          return (
                            <span className="font-mono tabular-nums font-medium">
                              {formatMinorUnits(
                                Number.isFinite(num) ? Math.round(num) : 0,
                                currency
                              )}
                            </span>
                          );
                        }
                        return (
                          <span className="font-mono tabular-nums font-medium">
                            {Number.isFinite(num) ? num.toFixed(1) : "0.0"}%
                          </span>
                        );
                      }}
                    />
                  }
                />
                {metric === "volume" ? (
                  <Area
                    type="monotone"
                    dataKey="gross_volume_minor"
                    stroke="var(--chart-1)"
                    strokeWidth={2}
                    fill="url(#aegisVolumeGrad)"
                  />
                ) : (
                  <Area
                    type="monotone"
                    dataKey="auth_rate_pct"
                    stroke="var(--chart-2)"
                    strokeWidth={2}
                    fill="url(#aegisAuthRateGrad)"
                  />
                )}
              </AreaChart>
            </ChartContainer>
          )}
        </CardContent>
      </Card>

      {/* Decline Reason Breakdown */}
      <Card>
        <CardHeader>
          <CardTitle>Decline Reason Breakdown</CardTitle>
          <CardDescription>
            Canonical processor decline codes across failed intents
          </CardDescription>
        </CardHeader>
        <CardContent>
          {declineReasons.length === 0 ? (
            <div className="flex h-64 flex-col items-center justify-center gap-2 rounded-lg border border-dashed p-4 text-center">
              <CheckCircle2 className="size-6 text-emerald-500" />
              <p className="text-sm font-medium">Zero Declines Recorded</p>
              <p className="text-xs text-muted-foreground">
                No failed payment intents in the current window.
              </p>
            </div>
          ) : (
            <ChartContainer
              config={declineChartConfig}
              className="h-64 w-full"
              data-testid="decline-breakdown-chart"
            >
              <BarChart
                data={declineReasons}
                layout="vertical"
                margin={{ top: 8, right: 16, left: 8, bottom: 8 }}
              >
                <CartesianGrid horizontal={false} strokeDasharray="3 3" />
                <XAxis type="number" allowDecimals={false} hide />
                <YAxis
                  dataKey="code"
                  type="category"
                  tickLine={false}
                  axisLine={false}
                  width={130}
                  tick={{ fontSize: 11 }}
                />
                <ChartTooltip content={<ChartTooltipContent />} />
                <Bar dataKey="count" radius={[0, 6, 6, 0]}>
                  {declineReasons.map((entry, idx) => (
                    <Cell
                      key={entry.code}
                      fill={DECLINE_COLORS[idx % DECLINE_COLORS.length]}
                    />
                  ))}
                </Bar>
              </BarChart>
            </ChartContainer>
          )}
        </CardContent>
      </Card>
    </div>
  );
}
