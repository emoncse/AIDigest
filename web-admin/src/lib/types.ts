// The admin API's wire types. These mirror the gateway's Rust serializers
// field for field; `null` means the gateway sent null, `?` means it may omit
// the key altogether.

export type ProviderKind = 'openai' | 'gemini' | 'anthropic' | 'openrouter' | 'omnirouter' | 'custom'
export type InjectionMode = 'prepend' | 'override' | 'append'
export type RoutingMode = 'sequential' | 'round_robin' | 'weighted'
export type LogSource = 'api' | 'playground'
export type LogOutcome = 'ok' | 'error' | 'cancelled' | 'failover'
export type StatsWindow = '1h' | '6h' | '24h' | '7d'

export interface Session {
  authenticated: boolean
  expires_at?: string
}

export interface ProviderKindInfo {
  kind: ProviderKind
  label: string
  default_base_url: string | null
  openai_compatible: boolean
}

export interface Meta {
  version: string
  started_at: string
  provider_kinds: ProviderKindInfo[]
  injection_modes: InjectionMode[]
  routing_modes: RoutingMode[]
  channel_key_prefix: string
  limits: {
    timeout_ms: { min: number; max: number; default: number }
    max_request_body_bytes: number
  }
  log_retention_days: number | null
  log_max_body_bytes: number
  breaker: { failure_threshold: number; cooldown_ms: number }
  expose_routing_headers: boolean
}

// --- providers ---------------------------------------------------------------

export interface LastTest {
  at: string
  ok: boolean
  latency_ms: number | null
  message: string | null
}

export interface Provider {
  id: string
  name: string
  kind: ProviderKind
  kind_label: string
  /** The override an operator entered; null when the kind's default is used. */
  base_url: string | null
  effective_base_url: string | null
  /** A masked reminder of the stored key, e.g. `sk-…3a6f`. The key itself never leaves the gateway. */
  api_key_hint: string
  /** False when the stored key can no longer be decrypted (the master key changed). */
  key_ok: boolean
  enabled: boolean
  route_count: number
  last_test: LastTest | null
  created_at: string
  updated_at: string
}

export interface ProviderInput {
  name: string
  kind: ProviderKind
  base_url?: string | null
  /** Omit on update to keep the stored key. */
  api_key?: string
  enabled: boolean
}

export interface ProviderTestInput {
  id?: string
  kind?: ProviderKind
  base_url?: string | null
  api_key?: string
}

export interface ProviderTestResult {
  ok: boolean
  status: number | null
  latency_ms: number
  message: string
  models?: number
}

// --- channels ----------------------------------------------------------------

export interface RouteHealth {
  state: 'closed' | 'open'
  consecutive_failures: number
  cooldown_remaining_ms: number
  successes: number
  failures: number
}

export interface ChannelRoute {
  id: string
  provider_id: string
  provider_name: string
  provider_kind: ProviderKind
  provider_enabled: boolean
  /** Empty: the model the client asked for is passed through. */
  model: string
  priority: number
  weight: number
  enabled: boolean
  /**
   * Whether the gateway can route to it: false when the route or its provider is switched off, or the
   * provider's key cannot be decrypted. The channel's own switch does not enter into it.
   */
  active: boolean
  health: RouteHealth | null
}

export interface Channel {
  id: string
  name: string
  description: string
  key_prefix: string
  system_prompt: string
  injection_mode: InjectionMode
  routing_mode: RoutingMode
  timeout_ms: number
  enabled: boolean
  routes: ChannelRoute[]
  key_rotated_at: string
  created_at: string
  updated_at: string
}

/** A channel together with its API key: returned once, on create and on regenerate. */
export interface ChannelWithKey extends Channel {
  api_key: string
}

export interface RouteInput {
  provider_id: string
  model: string
  priority: number
  weight: number
  enabled: boolean
}

export interface ChannelInput {
  name: string
  description: string
  system_prompt: string
  injection_mode: InjectionMode
  routing_mode: RoutingMode
  timeout_ms: number
  enabled: boolean
  routes: RouteInput[]
}

// --- audit log ---------------------------------------------------------------

export interface LogSummary {
  id: string
  created_at: string
  source: LogSource
  channel_id: string
  channel_name: string
  routing_mode: RoutingMode
  provider_id: string | null
  provider_name: string | null
  provider_kind: ProviderKind | null
  model_requested: string
  model_used: string | null
  stream: boolean
  status_code: number
  error_kind: string | null
  error_message: string | null
  finish_reason: string | null
  /** Routes tried. Routes that were passed over (`skipped`) are in `attempts` but not counted. */
  attempt_count: number
  request_preview: string | null
  response_preview: string | null
  ttft_ms: number | null
  latency_ms: number
  overhead_us: number
  prompt_tokens: number | null
  completion_tokens: number | null
  total_tokens: number | null
}

export type AttemptOutcome = 'success' | 'failover' | 'rejected' | 'skipped'

export interface Attempt {
  provider_id: string
  provider: string
  kind: ProviderKind
  model: string
  status: number | null
  outcome: AttemptOutcome
  error: string | null
  latency_ms: number
}

export interface LogDetail extends LogSummary {
  attempts: Attempt[]
  injection_mode: InjectionMode | null
  injected_prompt: string | null
  /** What the client sent. */
  request_body: unknown
  /** What the gateway sent to the provider that was tried last. */
  upstream_body: unknown
  /** What the client received (a stream is stored reassembled). */
  response_body: unknown
  client_ip: string | null
  user_agent: string | null
}

export interface LogQuery {
  q?: string
  channel_id?: string
  provider_id?: string
  source?: LogSource
  outcome?: LogOutcome
  from?: string
  to?: string
  limit?: number
  offset?: number
}

export interface LogPage {
  data: LogSummary[]
  total: number
  /** True when the count stopped at the gateway's cap and the real total is higher. */
  total_capped: boolean
  limit: number
  offset: number
}

// --- statistics --------------------------------------------------------------

export interface Totals {
  requests: number
  errors: number
  cancelled: number
  failovers: number
  streams: number
  prompt_tokens: number
  completion_tokens: number
  p50_latency_ms: number | null
  p95_latency_ms: number | null
  p50_ttft_ms: number | null
  p95_ttft_ms: number | null
  avg_overhead_us: number | null
}

export interface Bucket {
  bucket: string
  requests: number
  errors: number
  tokens: number
  p50_latency_ms: number | null
  p95_latency_ms: number | null
  p50_ttft_ms: number | null
}

export interface ProviderStat {
  provider_id: string | null
  /** Null for requests no provider served (refused or failed everywhere). */
  provider_name: string | null
  provider_kind: ProviderKind | null
  requests: number
  errors: number
  tokens: number
  avg_latency_ms: number | null
  p95_latency_ms: number | null
}

export interface ChannelStat {
  channel_id: string
  channel_name: string
  requests: number
  errors: number
  tokens: number
  avg_latency_ms: number | null
}

export interface ErrorAlert {
  id: string
  created_at: string
  channel_name: string
  provider_name: string | null
  model_used: string | null
  status_code: number
  error_kind: string | null
  error_message: string | null
  attempt_count: number
}

export interface MetricsSnapshot {
  at: string
  in_flight: number
  requests_per_second: number
  requests_1m: number
  errors_1m: number
  failovers_1m: number
  error_rate_1m: number
  tokens_1m: number
  p50_latency_ms: number | null
  p95_latency_ms: number | null
  p50_ttft_ms: number | null
  p95_ttft_ms: number | null
  log_queue_depth: number
  log_queue_capacity: number
  logs_written: number
  logs_dropped: number
  logs_failed: number
  auth_failures: number
  config_generation: number
  /** One point per second for the last minute, oldest first. */
  series: { seconds_ago: number; requests: number; errors: number }[]
  providers: { provider: string; requests: number; errors: number }[]
}

export interface Overview {
  window: StatsWindow
  since: string
  until: string
  bucket_seconds: number
  totals: Totals
  series: Bucket[]
  providers: ProviderStat[]
  channels: ChannelStat[]
  alerts: ErrorAlert[]
  live: MetricsSnapshot
}

/** A finished request, as pushed on the live feed. */
export interface RequestEvent {
  id: string
  created_at: string
  source: LogSource
  channel_name: string
  provider_name: string | null
  model: string | null
  stream: boolean
  status_code: number
  error_kind: string | null
  error_message: string | null
  attempt_count: number
  latency_ms: number
  ttft_ms: number | null
  total_tokens: number | null
}

export interface Readiness {
  status: 'ready' | 'degraded'
  database: boolean
  config_generation: number
}
