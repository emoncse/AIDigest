import { Bar, BarChart, CartesianGrid, ResponsiveContainer, Tooltip, XAxis, YAxis } from 'recharts'

import { formatCount, formatInteger, formatShare } from '@/lib/format'
import type { Bucket } from '@/lib/types'

import { TooltipFrame, TooltipRow } from './chart-tooltip'
import { AXIS_TICK, bucketRange, bucketTick } from './time-axis'

const SYNC_ID = 'traffic'
const MARGIN = { top: 6, right: 4, bottom: 0, left: 0 }
const Y_AXIS_WIDTH = 44
// The hovered step: a faint band. Without `stroke: 'none'` Recharts outlines it in light grey.
const CURSOR = { fill: 'var(--foreground)', fillOpacity: 0.07, stroke: 'none' }

interface TrafficChartProps {
  series: readonly Bucket[]
  bucketSeconds: number
}

/**
 * Requests and errors over time, as two aligned charts sharing one time axis.
 *
 * They are separate plots, each with its own scale, on purpose: stacked into
 * one column a handful of errors among thousands of requests is a sliver
 * nobody can see, and a second y-axis on the same plot would invent a
 * relationship between the two scales. Hovering either one reads out both.
 */
export function TrafficChart({ series, bucketSeconds }: TrafficChartProps) {
  const data = series as Bucket[]
  const errors = series.reduce((sum, bucket) => sum + bucket.errors, 0)

  return (
    <div className="flex flex-1 flex-col gap-1">
      <PlotLabel>Requests</PlotLabel>
      {/* The requests plot takes the height left over; the errors plot below keeps its own. */}
      <div className="relative min-h-40 flex-1">
        <ResponsiveContainer width="100%" height="100%" className="absolute inset-0">
          <BarChart data={data} syncId={SYNC_ID} margin={MARGIN} barCategoryGap={2} accessibilityLayer={false}>
            <CartesianGrid vertical={false} stroke="var(--chart-grid)" />
            <XAxis dataKey="bucket" hide />
            <YAxis
              width={Y_AXIS_WIDTH}
              tickLine={false}
              axisLine={false}
              tick={AXIS_TICK}
              tickCount={4}
              allowDecimals={false}
              tickFormatter={formatCount}
            />
            <Tooltip
              cursor={CURSOR}
              isAnimationActive={false}
              offset={14}
              content={({ active, payload }) => {
                const bucket = payload[0]?.payload as Bucket | undefined
                if (!active || !bucket) return null
                return (
                  <TooltipFrame title={bucketRange(bucket.bucket, bucketSeconds)}>
                    <TooltipRow color="var(--series-1)" shape="box" label="Requests" value={formatInteger(bucket.requests)} />
                    <TooltipRow color="var(--status-critical)" shape="box" label="Errors" value={formatInteger(bucket.errors)} />
                    <TooltipRow label="Error rate" value={formatShare(bucket.errors, bucket.requests)} />
                    <TooltipRow label="Tokens" value={formatCount(bucket.tokens)} />
                  </TooltipFrame>
                )
              }}
            />
            <Bar
              dataKey="requests"
              fill="var(--series-1)"
              radius={[4, 4, 0, 0]}
              maxBarSize={24}
              isAnimationActive={false}
              activeBar={{ fillOpacity: 0.8 }}
            />
          </BarChart>
        </ResponsiveContainer>
      </div>

      <PlotLabel className="mt-2">Errors</PlotLabel>
      <div className="relative h-28">
        <ResponsiveContainer width="100%" height="100%">
          <BarChart data={data} syncId={SYNC_ID} margin={MARGIN} barCategoryGap={2} accessibilityLayer={false}>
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
              width={Y_AXIS_WIDTH}
              tickLine={false}
              axisLine={false}
              tick={AXIS_TICK}
              tickCount={3}
              allowDecimals={false}
              domain={[0, (max: number) => Math.max(1, max)]}
              tickFormatter={formatCount}
            />
            {/* The cursor follows the plot above; its tooltip already reads out both. */}
            <Tooltip cursor={CURSOR} isAnimationActive={false} content={() => null} />
            <Bar
              dataKey="errors"
              fill="var(--status-critical)"
              radius={[4, 4, 0, 0]}
              maxBarSize={24}
              isAnimationActive={false}
              activeBar={{ fillOpacity: 0.8 }}
            />
          </BarChart>
        </ResponsiveContainer>
        {errors === 0 && (
          <p className="pointer-events-none absolute inset-x-0 top-6 text-center text-xs text-muted-foreground">
            No errors in this window
          </p>
        )}
      </div>
    </div>
  )
}

function PlotLabel({ className, children }: { className?: string; children: React.ReactNode }) {
  return <p className={`text-xs font-medium text-muted-foreground ${className ?? ''}`}>{children}</p>
}
