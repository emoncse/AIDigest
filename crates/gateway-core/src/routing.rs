//! Attempt planning: which upstream to try first and which to fall back to.
//!
//! A [`Router`] belongs to one channel. For every request it produces a
//! *plan* — every usable route, in the order they should be tried — so the
//! three routing modes differ only in how they order that list:
//!
//! * `sequential` — priority order, always.
//! * `round_robin` — a rotation that advances by one route per request.
//! * `weighted` — the first route is drawn so that traffic matches the
//!   configured percentages; the rest follow heaviest-first as fallbacks.
//!
//! Planning takes one `fetch_add` on an atomic counter and no locks, and the
//! counter outlives configuration reloads, so editing a channel does not
//! restart its rotation.
//!
//! On top of the mode's order sits a per-route circuit breaker
//! ([`RouteHealth`]): a route that keeps failing is moved to the back of the
//! plan for a cool-down period instead of being tried first on every request.
//! It is demoted, never removed — a channel with a single route still uses it.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use uuid::Uuid;

use crate::cache::ProviderRuntime;
use crate::model::RoutingMode;

/// Weights above this are clamped. The schema allows 0..=100; the clamp only
/// bounds the size of the weighted sequence if that ever changes.
const MAX_WEIGHT: u32 = 1_000;

/// Milliseconds on a monotonic clock that starts with the process. Wall-clock
/// time can jump backwards, which would hold a breaker open indefinitely.
pub fn monotonic_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    let start = *START.get_or_init(Instant::now);
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Whether an upstream HTTP status should send the request to the next route.
///
/// Rate limits, server errors and timeouts are the obvious cases. Credential
/// and billing failures (401, 402, 403) and an unknown model (404) are
/// included because they describe a broken *route*, not a bad request: another
/// provider can still answer. Other 4xx statuses mean the request itself is at
/// fault and would fail everywhere, so they are returned to the client as-is.
pub fn should_failover(status: u16) -> bool {
    matches!(status, 401 | 402 | 403 | 404 | 408 | 429 | 500..=599)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BreakerPolicy {
    /// Consecutive failures that open the breaker. Zero disables it.
    pub failure_threshold: u32,
    /// How long an open breaker keeps its route at the back of the plan.
    pub cooldown: Duration,
}

impl BreakerPolicy {
    pub const DISABLED: Self = Self { failure_threshold: 0, cooldown: Duration::ZERO };
}

impl Default for BreakerPolicy {
    fn default() -> Self {
        Self { failure_threshold: 3, cooldown: Duration::from_secs(30) }
    }
}

/// Failure tracking for one route. Shared by every request on the channel and
/// updated with plain atomic stores, so a slightly stale read is possible and
/// harmless: the worst case is one extra attempt against a failing upstream.
#[derive(Debug)]
pub struct RouteHealth {
    policy: BreakerPolicy,
    consecutive_failures: AtomicU32,
    /// Monotonic time until which the route is demoted; zero when closed.
    open_until_ms: AtomicU64,
    successes: AtomicU64,
    failures: AtomicU64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BreakerState {
    Closed,
    Open,
}

/// A point-in-time view of a route's health, for the admin API.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct HealthSnapshot {
    pub state: BreakerState,
    pub consecutive_failures: u32,
    pub cooldown_remaining_ms: u64,
    pub successes: u64,
    pub failures: u64,
}

impl RouteHealth {
    pub fn new(policy: BreakerPolicy) -> Self {
        Self {
            policy,
            consecutive_failures: AtomicU32::new(0),
            open_until_ms: AtomicU64::new(0),
            successes: AtomicU64::new(0),
            failures: AtomicU64::new(0),
        }
    }

    pub fn record_success(&self) {
        self.successes.fetch_add(1, Ordering::Relaxed);
        self.consecutive_failures.store(0, Ordering::Relaxed);
        self.open_until_ms.store(0, Ordering::Relaxed);
    }

    /// Records a failover-class failure. Once the cool-down has passed the
    /// route is tried in its normal position again; the failure count is only
    /// cleared by a success, so a single further failure re-opens the breaker.
    pub fn record_failure(&self, now_ms: u64) {
        self.failures.fetch_add(1, Ordering::Relaxed);
        // Saturating, so that a route which has been down for weeks cannot wrap
        // the counter round to "healthy".
        let run = self
            .consecutive_failures
            .update(Ordering::Relaxed, Ordering::Relaxed, |run| run.saturating_add(1))
            .saturating_add(1);

        let threshold = self.policy.failure_threshold;
        if threshold > 0 && run >= threshold {
            let cooldown = u64::try_from(self.policy.cooldown.as_millis()).unwrap_or(u64::MAX);
            self.open_until_ms.store(now_ms.saturating_add(cooldown), Ordering::Relaxed);
        }
    }

    pub fn is_available(&self, now_ms: u64) -> bool {
        now_ms >= self.open_until_ms.load(Ordering::Relaxed)
    }

    pub fn snapshot(&self, now_ms: u64) -> HealthSnapshot {
        let remaining = self.open_until_ms.load(Ordering::Relaxed).saturating_sub(now_ms);
        HealthSnapshot {
            state: if remaining > 0 { BreakerState::Open } else { BreakerState::Closed },
            consecutive_failures: self.consecutive_failures.load(Ordering::Relaxed),
            cooldown_remaining_ms: remaining,
            successes: self.successes.load(Ordering::Relaxed),
            failures: self.failures.load(Ordering::Relaxed),
        }
    }
}

/// One upstream a channel may send to.
#[derive(Clone, Debug)]
pub struct RouteTarget {
    pub id: Uuid,
    pub provider: Arc<ProviderRuntime>,
    /// Model to send upstream. `None` forwards whatever the client asked for.
    pub model: Option<Arc<str>>,
    /// Lower is tried earlier.
    pub priority: i32,
    /// Share of traffic in `weighted` mode, relative to the other routes.
    pub weight: u32,
    pub health: Arc<RouteHealth>,
}

impl RouteTarget {
    /// The model this route sends upstream for a request that asked for
    /// `requested`.
    pub fn upstream_model<'a>(&'a self, requested: &'a str) -> &'a str {
        self.model.as_deref().unwrap_or(requested)
    }
}

/// The routing table of one channel.
#[derive(Debug)]
pub struct Router {
    mode: RoutingMode,
    /// Sorted by priority.
    routes: Box<[RouteTarget]>,
    /// Requests planned so far. Shared with the previous configuration
    /// snapshot so that a reload does not reset the rotation.
    cursor: Arc<AtomicU64>,
    /// `weighted` only: one full cycle of first choices, as route indexes.
    slots: Box<[usize]>,
    /// `weighted` only: fallback order — heaviest first, zero-weight last.
    by_weight: Box<[usize]>,
}

impl Router {
    pub fn new(mode: RoutingMode, mut routes: Vec<RouteTarget>, cursor: Arc<AtomicU64>) -> Self {
        // Stable, so routes with equal priority keep the order they were given.
        routes.sort_by_key(|route| route.priority);

        let (slots, by_weight) = if mode == RoutingMode::Weighted {
            let weights: Vec<u32> = routes.iter().map(|route| route.weight.min(MAX_WEIGHT)).collect();
            let mut by_weight: Vec<usize> = (0..weights.len()).collect();
            by_weight.sort_by_key(|&index| std::cmp::Reverse(weights.get(index).copied().unwrap_or(0)));
            (smooth_weighted_cycle(&weights), by_weight)
        } else {
            (Vec::new(), Vec::new())
        };

        Self {
            mode,
            routes: routes.into_boxed_slice(),
            cursor,
            slots: slots.into_boxed_slice(),
            by_weight: by_weight.into_boxed_slice(),
        }
    }

    pub fn mode(&self) -> RoutingMode {
        self.mode
    }

    /// The channel's usable routes, in priority order.
    pub fn routes(&self) -> &[RouteTarget] {
        &self.routes
    }

    pub fn is_empty(&self) -> bool {
        self.routes.is_empty()
    }

    /// The order in which to try this channel's routes for one request, as
    /// indexes into [`routes`](Self::routes). Every route appears exactly once.
    pub fn plan(&self, now_ms: u64) -> Vec<usize> {
        let count = self.routes.len();
        let mut order = Vec::with_capacity(count);
        if count == 0 {
            return order;
        }

        match self.mode {
            RoutingMode::Sequential => order.extend(0..count),
            RoutingMode::RoundRobin => self.rotation(&mut order),
            RoutingMode::Weighted => match self.weighted_first() {
                Some(first) => {
                    order.push(first);
                    order.extend(self.by_weight.iter().copied().filter(|&index| index != first));
                }
                // Every weight is zero: there is no distribution to honour,
                // so share the traffic evenly rather than refuse it.
                None => self.rotation(&mut order),
            },
        }

        self.demote_cooling(&mut order, now_ms);
        order
    }

    fn tick(&self) -> u64 {
        self.cursor.fetch_add(1, Ordering::Relaxed)
    }

    fn rotation(&self, order: &mut Vec<usize>) {
        let count = self.routes.len();
        let start = position(self.tick(), count);
        order.extend((0..count).map(|offset| (start + offset) % count));
    }

    fn weighted_first(&self) -> Option<usize> {
        if self.slots.is_empty() {
            return None;
        }
        self.slots.get(position(self.tick(), self.slots.len())).copied()
    }

    /// Moves routes with an open breaker behind the healthy ones, keeping the
    /// relative order within each group.
    fn demote_cooling(&self, order: &mut [usize], now_ms: u64) {
        if order.len() < 2 || self.routes.iter().all(|route| route.health.is_available(now_ms)) {
            return;
        }
        // Read each breaker once: the sort needs keys that do not change
        // underneath it while other requests record their outcomes.
        let cooling: Vec<bool> = self.routes.iter().map(|route| !route.health.is_available(now_ms)).collect();
        order.sort_by_key(|&index| cooling.get(index).copied().unwrap_or(false));
    }
}

/// `tick mod len`, as an index. `len` is never zero at the call sites.
fn position(tick: u64, len: usize) -> usize {
    let len = u64::try_from(len).unwrap_or(u64::MAX).max(1);
    usize::try_from(tick % len).unwrap_or(0)
}

/// One cycle of smooth weighted round-robin over `weights`.
///
/// The cycle has `sum(weights) / gcd(weights)` entries and contains each index
/// exactly in proportion to its weight, spread out rather than bunched: 5/3/2
/// gives `a b c a a b a c b a`, not `a a a a a b b b c c`. Walking it with a
/// shared counter therefore yields an exact distribution, not a statistical
/// one, with no burst against any single provider.
fn smooth_weighted_cycle(weights: &[u32]) -> Vec<usize> {
    let divisor = weights.iter().copied().filter(|&weight| weight > 0).fold(0, gcd);
    if divisor == 0 {
        return Vec::new();
    }
    let shares: Vec<i64> = weights.iter().map(|&weight| i64::from(weight / divisor)).collect();
    let total: i64 = shares.iter().sum();

    let mut current = vec![0_i64; shares.len()];
    let mut cycle = Vec::with_capacity(usize::try_from(total).unwrap_or(0));
    for _ in 0..total {
        let mut best: Option<(usize, i64)> = None;
        for (index, (running, share)) in current.iter_mut().zip(&shares).enumerate() {
            *running += share;
            // Strictly greater: ties go to the higher-priority (earlier) route,
            // and a zero-weight route, whose total never rises, is never picked.
            if *share > 0 && best.is_none_or(|(_, highest)| *running > highest) {
                best = Some((index, *running));
            }
        }
        let Some((chosen, _)) = best else { break };
        if let Some(running) = current.get_mut(chosen) {
            *running -= total;
        }
        cycle.push(chosen);
    }
    cycle
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::crypto::Secret;
    use crate::model::ProviderKind;

    const NOW: u64 = 1_000_000;

    fn route(name: &str, priority: i32, weight: u32) -> RouteTarget {
        route_with(name, priority, weight, BreakerPolicy::default())
    }

    fn route_with(name: &str, priority: i32, weight: u32, policy: BreakerPolicy) -> RouteTarget {
        RouteTarget {
            id: Uuid::now_v7(),
            provider: Arc::new(ProviderRuntime {
                id: Uuid::now_v7(),
                name: Arc::from(name),
                kind: ProviderKind::Custom,
                base_url: Arc::from("https://example.test/v1"),
                api_key: Secret::new("k"),
            }),
            model: None,
            priority,
            weight,
            health: Arc::new(RouteHealth::new(policy)),
        }
    }

    fn router(mode: RoutingMode, routes: Vec<RouteTarget>) -> Router {
        Router::new(mode, routes, Arc::new(AtomicU64::new(0)))
    }

    fn names(router: &Router, plan: &[usize]) -> Vec<String> {
        plan.iter().map(|&index| router.routes()[index].provider.name.to_string()).collect()
    }

    fn first_choices(router: &Router, requests: usize) -> HashMap<String, usize> {
        let mut counts = HashMap::new();
        for _ in 0..requests {
            let plan = router.plan(NOW);
            *counts.entry(names(router, &plan).remove(0)).or_insert(0) += 1;
        }
        counts
    }

    fn assert_is_permutation(plan: &[usize], len: usize) {
        let mut sorted = plan.to_vec();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..len).collect::<Vec<_>>(), "every route exactly once: {plan:?}");
    }

    #[test]
    fn sequential_always_follows_priority() {
        let router = router(RoutingMode::Sequential, vec![route("c", 30, 0), route("a", 10, 0), route("b", 20, 0)]);
        for _ in 0..5 {
            assert_eq!(names(&router, &router.plan(NOW)), ["a", "b", "c"]);
        }
    }

    #[test]
    fn equal_priorities_keep_their_given_order() {
        let router =
            router(RoutingMode::Sequential, vec![route("first", 0, 0), route("second", 0, 0), route("third", 0, 0)]);
        assert_eq!(names(&router, &router.plan(NOW)), ["first", "second", "third"]);
    }

    #[test]
    fn round_robin_rotates_and_keeps_the_others_as_fallbacks() {
        let router = router(RoutingMode::RoundRobin, vec![route("a", 1, 0), route("b", 2, 0), route("c", 3, 0)]);
        assert_eq!(names(&router, &router.plan(NOW)), ["a", "b", "c"]);
        assert_eq!(names(&router, &router.plan(NOW)), ["b", "c", "a"]);
        assert_eq!(names(&router, &router.plan(NOW)), ["c", "a", "b"]);
        assert_eq!(names(&router, &router.plan(NOW)), ["a", "b", "c"]);
    }

    #[test]
    fn round_robin_is_exact_under_concurrency() {
        let router = Arc::new(router(
            RoutingMode::RoundRobin,
            vec![route("a", 1, 0), route("b", 2, 0), route("c", 3, 0), route("d", 4, 0)],
        ));
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let router = Arc::clone(&router);
                std::thread::spawn(move || {
                    let mut firsts = [0_usize; 4];
                    for _ in 0..10_000 {
                        firsts[router.plan(NOW)[0]] += 1;
                    }
                    firsts
                })
            })
            .collect();

        let mut totals = [0_usize; 4];
        for thread in threads {
            for (total, count) in totals.iter_mut().zip(thread.join().unwrap()) {
                *total += count;
            }
        }
        assert_eq!(totals, [20_000; 4], "an atomic counter loses no ticks");
    }

    #[test]
    fn weighted_matches_the_configured_percentages_exactly() {
        let router = router(
            RoutingMode::Weighted,
            vec![route("openrouter", 1, 50), route("gemini", 2, 30), route("anthropic", 3, 20)],
        );
        let counts = first_choices(&router, 1000);
        assert_eq!(counts["openrouter"], 500);
        assert_eq!(counts["gemini"], 300);
        assert_eq!(counts["anthropic"], 200);
    }

    #[test]
    fn weighted_spreads_each_route_through_the_cycle() {
        assert_eq!(smooth_weighted_cycle(&[50, 30, 20]), [0, 1, 2, 0, 0, 1, 0, 2, 1, 0]);
        // No route is ever picked three times running at 50%.
        let router = router(RoutingMode::Weighted, vec![route("a", 1, 50), route("b", 2, 30), route("c", 3, 20)]);
        let sequence: Vec<usize> = (0..100).map(|_| router.plan(NOW)[0]).collect();
        assert!(sequence.windows(3).all(|w| !(w[0] == w[1] && w[1] == w[2])), "{sequence:?}");
    }

    #[test]
    fn weights_are_relative_not_required_to_total_100() {
        let router = router(RoutingMode::Weighted, vec![route("a", 1, 3), route("b", 2, 1)]);
        let counts = first_choices(&router, 400);
        assert_eq!((counts["a"], counts["b"]), (300, 100));
        assert_eq!(smooth_weighted_cycle(&[33, 33, 34]).len(), 100);
        assert_eq!(smooth_weighted_cycle(&[100]), [0]);
    }

    #[test]
    fn weighted_falls_back_heaviest_first() {
        let router = router(
            RoutingMode::Weighted,
            vec![route("small", 1, 10), route("large", 2, 60), route("medium", 3, 30), route("spare", 4, 0)],
        );
        for _ in 0..20 {
            let plan = router.plan(NOW);
            assert_is_permutation(&plan, 4);
            let order = names(&router, &plan);
            let fallbacks: Vec<&str> = order[1..].iter().map(String::as_str).collect();
            let expected: Vec<&str> =
                ["large", "medium", "small", "spare"].into_iter().filter(|name| *name != order[0]).collect();
            assert_eq!(fallbacks, expected);
        }
    }

    #[test]
    fn a_zero_weight_route_is_only_ever_a_fallback() {
        let router = router(RoutingMode::Weighted, vec![route("spare", 1, 0), route("main", 2, 100)]);
        let counts = first_choices(&router, 50);
        assert_eq!(counts.get("spare"), None);
        assert_eq!(names(&router, &router.plan(NOW)), ["main", "spare"]);
    }

    #[test]
    fn all_zero_weights_degrade_to_an_even_rotation() {
        let router = router(RoutingMode::Weighted, vec![route("a", 1, 0), route("b", 2, 0)]);
        let counts = first_choices(&router, 100);
        assert_eq!((counts["a"], counts["b"]), (50, 50));
    }

    #[test]
    fn every_mode_plans_every_route_exactly_once() {
        for mode in RoutingMode::ALL {
            let router = router(mode, vec![route("a", 1, 50), route("b", 2, 0), route("c", 3, 25), route("d", 4, 25)]);
            for _ in 0..50 {
                assert_is_permutation(&router.plan(NOW), 4);
            }
        }
    }

    #[test]
    fn an_empty_router_plans_nothing() {
        for mode in RoutingMode::ALL {
            let router = router(mode, Vec::new());
            assert!(router.is_empty());
            assert!(router.plan(NOW).is_empty());
        }
    }

    #[test]
    fn the_breaker_opens_after_consecutive_failures_and_closes_on_success() {
        let health = RouteHealth::new(BreakerPolicy { failure_threshold: 3, cooldown: Duration::from_secs(30) });
        health.record_failure(NOW);
        health.record_failure(NOW);
        assert!(health.is_available(NOW), "two failures are not enough");

        health.record_failure(NOW);
        assert!(!health.is_available(NOW));
        assert!(!health.is_available(NOW + 29_999));
        assert!(health.is_available(NOW + 30_000), "the cool-down has passed");

        let open = health.snapshot(NOW + 10_000);
        assert_eq!(open.state, BreakerState::Open);
        assert_eq!(open.cooldown_remaining_ms, 20_000);
        assert_eq!((open.consecutive_failures, open.failures, open.successes), (3, 3, 0));

        health.record_success();
        assert!(health.is_available(NOW));
        assert_eq!(health.snapshot(NOW).state, BreakerState::Closed);
        assert_eq!(health.snapshot(NOW).consecutive_failures, 0);
    }

    #[test]
    fn a_success_in_between_resets_the_failure_run() {
        let health = RouteHealth::new(BreakerPolicy::default());
        for _ in 0..10 {
            health.record_failure(NOW);
            health.record_failure(NOW);
            health.record_success();
        }
        assert!(health.is_available(NOW));
    }

    #[test]
    fn a_failed_probe_after_the_cool_down_reopens_immediately() {
        let health = RouteHealth::new(BreakerPolicy { failure_threshold: 3, cooldown: Duration::from_secs(30) });
        for _ in 0..3 {
            health.record_failure(NOW);
        }
        let later = NOW + 30_000;
        assert!(health.is_available(later));
        health.record_failure(later);
        assert!(!health.is_available(later + 1), "one failed probe is enough");
    }

    #[test]
    fn a_disabled_breaker_never_opens() {
        let health = RouteHealth::new(BreakerPolicy::DISABLED);
        for _ in 0..100 {
            health.record_failure(NOW);
        }
        assert!(health.is_available(NOW));
    }

    #[test]
    fn a_cooling_route_is_demoted_but_stays_in_the_plan() {
        let router = router(RoutingMode::Sequential, vec![route("a", 1, 0), route("b", 2, 0), route("c", 3, 0)]);
        for _ in 0..3 {
            router.routes()[0].health.record_failure(NOW);
        }
        assert_eq!(names(&router, &router.plan(NOW)), ["b", "c", "a"]);
        assert_eq!(names(&router, &router.plan(NOW + 30_000)), ["a", "b", "c"], "restored after the cool-down");
    }

    #[test]
    fn a_cooling_routes_share_goes_to_the_fallbacks() {
        let router = router(RoutingMode::Weighted, vec![route("a", 1, 50), route("b", 2, 30), route("c", 3, 20)]);
        for _ in 0..3 {
            router.routes()[0].health.record_failure(NOW);
        }
        let counts = first_choices(&router, 1000);
        assert_eq!(counts.get("a"), None);
        // a's half of the traffic lands on its first fallback, b.
        assert_eq!((counts["b"], counts["c"]), (800, 200));
    }

    #[test]
    fn a_single_route_is_used_even_while_cooling() {
        let router = router(RoutingMode::Sequential, vec![route("only", 1, 0)]);
        for _ in 0..5 {
            router.routes()[0].health.record_failure(NOW);
        }
        assert_eq!(router.plan(NOW), [0]);
    }

    #[test]
    fn when_everything_is_cooling_the_original_order_is_kept() {
        let router = router(RoutingMode::Sequential, vec![route("a", 1, 0), route("b", 2, 0)]);
        for route in router.routes() {
            for _ in 0..3 {
                route.health.record_failure(NOW);
            }
        }
        assert_eq!(names(&router, &router.plan(NOW)), ["a", "b"]);
    }

    #[test]
    fn a_route_pins_its_model_or_forwards_the_clients() {
        let mut pinned = route("a", 1, 0);
        pinned.model = Some(Arc::from("claude-opus-5-5"));
        assert_eq!(pinned.upstream_model("gpt-4o"), "claude-opus-5-5");
        assert_eq!(route("b", 1, 0).upstream_model("gpt-4o"), "gpt-4o");
    }

    #[test]
    fn failover_covers_outages_and_broken_routes_but_not_bad_requests() {
        for status in [401, 402, 403, 404, 408, 429, 500, 502, 503, 504, 529] {
            assert!(should_failover(status), "{status}");
        }
        for status in [200, 204, 400, 409, 413, 422] {
            assert!(!should_failover(status), "{status}");
        }
    }

    #[test]
    fn the_clock_does_not_go_backwards() {
        let first = monotonic_ms();
        let second = monotonic_ms();
        assert!(second >= first);
    }
}
