import { CartesianGrid, Line, LineChart, ResponsiveContainer, Tooltip, XAxis, YAxis } from 'recharts'

import { formatDuration, formatInteger } from '@/lib/format'
import type { Bucket } from '@/lib/types'

import { TooltipFrame, TooltipRow } from './chart-tooltip'
import { AXIS_TICK, bucketRange, bucketTick, durationAxis } from './time-axis'

export const P50_COLOR = 'var(--ordinal-low)'
export const P95_COLOR = 'var(--ordinal-high)'

interface LatencyChartProps {
  series: readonly Bucket[]
  bucketSeconds: number
}

/**
 * Median and tail latency over time. The two lines are one measure at two
 * percentiles, an ordered pair, so they share a hue and differ in lightness
 * rather than taking two unrelated colours.
 */
export function LatencyChart({ series, bucketSeconds }: LatencyChartProps) {
  const data = series as Bucket[]
  const axis = durationAxis(Math.max(0, ...data.map((bucket) => bucket.p95_latency_ms ?? bucket.p50_latency_ms ?? 0)))

  // A bucket with traffic between two empty ones has no neighbours to draw a
  // line to; give such points a dot so they do not vanish.
  const isolated = (index: number, key: 'p50_latency_ms' | 'p95_latency_ms') =>
    data[index]?.[key] != null && data[index - 1]?.[key] == null && data[index + 1]?.[key] == null

  const dot = (key: 'p50_latency_ms' | 'p95_latency_ms', color: string) =>
    function Dot(props: { cx?: number; cy?: number; index?: number }) {
      const { cx, cy, index } = props
      if (cx == null || cy == null || index == null || !isolated(index, key)) return <g key={`${key}-${index}`} />
      return <circle key={`${key}-${index}`} cx={cx} cy={cy} r={3} fill={color} />
    }

  return (
    // At least 16rem, and as tall as the card allows. The plot is positioned
    // inside so that its size follows the box and never feeds back into it.
    <div className="relative min-h-64 flex-1">
      <ResponsiveContainer width="100%" height="100%" className="absolute inset-0">
        <LineChart data={data} margin={{ top: 6, right: 4, bottom: 0, left: 0 }} accessibilityLayer={false}>
          <CartesianGrid vertical={false} stroke="var(--chart-grid)" />
          <XAxis
            dataKey="bucket"
            tickLine={false}
            axisLine={{ stroke: 'var(--chart-axis)' }}
            tick={AXIS_TICK}
            tickMargin={6}
            minTickGap={56}
            interval="preserveStartEnd"
            tickFormatter={(value: string) => bucketTick(value, bucketSeconds)}
          />
          <YAxis
            width={52}
            tickLine={false}
            axisLine={false}
            tick={AXIS_TICK}
            ticks={axis.ticks}
            domain={[0, axis.top]}
            tickFormatter={axis.format}
          />
          <Tooltip
            cursor={{ stroke: 'var(--chart-axis)', strokeWidth: 1 }}
            isAnimationActive={false}
            offset={14}
            content={({ active, payload }) => {
              const bucket = payload[0]?.payload as Bucket | undefined
              if (!active || !bucket) return null
              return (
                <TooltipFrame title={bucketRange(bucket.bucket, bucketSeconds)}>
                  <TooltipRow color={P95_COLOR} label="p95" value={formatDuration(bucket.p95_latency_ms)} />
                  <TooltipRow color={P50_COLOR} label="p50" value={formatDuration(bucket.p50_latency_ms)} />
                  <TooltipRow label="First token, p50" value={formatDuration(bucket.p50_ttft_ms)} />
                  <TooltipRow label="Requests" value={formatInteger(bucket.requests)} />
                </TooltipFrame>
              )
            }}
          />
          <Line
            dataKey="p95_latency_ms"
            name="p95"
            type="linear"
            stroke={P95_COLOR}
            strokeWidth={2}
            strokeLinejoin="round"
            strokeLinecap="round"
            dot={dot('p95_latency_ms', P95_COLOR)}
            activeDot={{ r: 4, fill: P95_COLOR, stroke: 'var(--card)', strokeWidth: 2 }}
            connectNulls={false}
            isAnimationActive={false}
          />
          <Line
            dataKey="p50_latency_ms"
            name="p50"
            type="linear"
            stroke={P50_COLOR}
            strokeWidth={2}
            strokeLinejoin="round"
            strokeLinecap="round"
            dot={dot('p50_latency_ms', P50_COLOR)}
            activeDot={{ r: 4, fill: P50_COLOR, stroke: 'var(--card)', strokeWidth: 2 }}
            connectNulls={false}
            isAnimationActive={false}
          />
        </LineChart>
      </ResponsiveContainer>
    </div>
  )
}
