//! The configuration the request path reads: channels, their routes, and the
//! decrypted provider credentials.
//!
//! The whole configuration lives in one immutable [`Snapshot`] behind an
//! [`ArcSwap`]. A request resolves its channel with one lock-free pointer load
//! and one hash lookup, then works from an `Arc<ChannelRuntime>` that cannot
//! change underneath it. An admin edit builds a complete new snapshot and
//! swaps it in atomically, so no request ever observes a half-applied change
//! (a channel pointing at a provider that has not been updated yet, say).
//!
//! Two pieces of state deliberately outlive a snapshot, held in [`DashMap`]s
//! keyed by id and re-attached on every rebuild: each route's circuit breaker
//! and each channel's rotation counter. Without that, saving any channel would
//! forget which upstreams are currently failing and restart every rotation.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Duration;

use arc_swap::ArcSwap;
use dashmap::DashMap;
use uuid::Uuid;

use crate::crypto::{KeyHash, Secret, hash_api_key};
use crate::model::{InjectionMode, ProviderKind, RoutingMode};
use crate::routing::{BreakerPolicy, RouteHealth, RouteTarget, Router};

/// A provider as stored, with its credential already decrypted.
#[derive(Debug)]
pub struct ProviderSpec {
    pub id: Uuid,
    pub name: String,
    pub kind: ProviderKind,
    /// `None` uses the vendor's public endpoint.
    pub base_url: Option<String>,
    pub api_key: Secret,
    pub enabled: bool,
}

#[derive(Clone, Debug)]
pub struct RouteSpec {
    pub id: Uuid,
    pub provider_id: Uuid,
    /// Empty forwards the model named by the client.
    pub model: String,
    pub priority: i32,
    pub weight: u32,
    pub enabled: bool,
}

#[derive(Clone, Debug)]
pub struct ChannelSpec {
    pub id: Uuid,
    pub name: String,
    pub key_hash: KeyHash,
    pub system_prompt: String,
    pub injection_mode: InjectionMode,
    pub routing_mode: RoutingMode,
    pub timeout: Duration,
    pub enabled: bool,
    /// In creation order; used to break ties between equal priorities.
    pub routes: Vec<RouteSpec>,
}

/// A provider that requests can be sent to.
#[derive(Debug)]
pub struct ProviderRuntime {
    pub id: Uuid,
    pub name: Arc<str>,
    pub kind: ProviderKind,
    /// Resolved, without a trailing slash.
    pub base_url: Arc<str>,
    pub api_key: Secret,
}

/// Everything needed to serve a request on one channel.
#[derive(Debug)]
pub struct ChannelRuntime {
    pub id: Uuid,
    pub name: Arc<str>,
    /// Disabled channels stay in the snapshot so that their key is refused
    /// with "disabled" rather than "unknown".
    pub enabled: bool,
    /// `None` when the channel has no prompt to inject.
    pub system_prompt: Option<Arc<str>>,
    pub injection_mode: InjectionMode,
    pub routing_mode: RoutingMode,
    /// Budget for one upstream attempt.
    pub timeout: Duration,
    pub router: Router,
}

#[derive(Debug, Default)]
struct Snapshot {
    by_key: HashMap<KeyHash, Arc<ChannelRuntime>>,
    by_id: HashMap<Uuid, Arc<ChannelRuntime>>,
    generation: u64,
}

/// What an [`install`](StateCache::install) produced, for logging.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InstallSummary {
    pub generation: u64,
    pub providers: usize,
    pub channels: usize,
    /// Routes that requests can actually use.
    pub routes: usize,
    /// Routes left out because they, or their provider, are disabled.
    pub inactive_routes: usize,
}

#[derive(Debug)]
pub struct StateCache {
    snapshot: ArcSwap<Snapshot>,
    health: DashMap<Uuid, Arc<RouteHealth>>,
    cursors: DashMap<Uuid, Arc<AtomicU64>>,
    policy: BreakerPolicy,
}

impl Default for StateCache {
    fn default() -> Self {
        Self::new(BreakerPolicy::default())
    }
}

impl StateCache {
    /// An empty cache: every key is unknown until the first `install`.
    pub fn new(policy: BreakerPolicy) -> Self {
        Self {
            snapshot: ArcSwap::from_pointee(Snapshot::default()),
            health: DashMap::new(),
            cursors: DashMap::new(),
            policy,
        }
    }

    /// Replaces the whole configuration.
    ///
    /// Readers switch to the new snapshot atomically; requests already in
    /// flight finish against the one they started with. Callers must not run
    /// two installs concurrently — the later *call*, not the later data, would
    /// win — so the server funnels every reload through a single task.
    pub fn install(&self, providers: Vec<ProviderSpec>, channels: Vec<ChannelSpec>) -> InstallSummary {
        let providers: HashMap<Uuid, Arc<ProviderRuntime>> = providers
            .into_iter()
            .filter(|provider| provider.enabled)
            .filter_map(|provider| {
                let Some(base_url) = provider.kind.resolve_base_url(provider.base_url.as_deref()) else {
                    tracing::warn!(provider = %provider.name, "provider has no base URL; its routes are inactive");
                    return None;
                };
                let runtime = ProviderRuntime {
                    id: provider.id,
                    name: Arc::from(provider.name),
                    kind: provider.kind,
                    base_url: Arc::from(base_url),
                    api_key: provider.api_key,
                };
                Some((provider.id, Arc::new(runtime)))
            })
            .collect();

        let mut by_key = HashMap::with_capacity(channels.len());
        let mut by_id = HashMap::with_capacity(channels.len());
        let mut live_routes: HashSet<Uuid> = HashSet::new();
        let mut inactive_routes = 0;

        for channel in channels {
            let mut targets = Vec::with_capacity(channel.routes.len());
            for route in &channel.routes {
                let provider = providers.get(&route.provider_id).filter(|_| route.enabled);
                let Some(provider) = provider else {
                    inactive_routes += 1;
                    continue;
                };
                live_routes.insert(route.id);
                let health =
                    Arc::clone(&self.health.entry(route.id).or_insert_with(|| Arc::new(RouteHealth::new(self.policy))));
                let model = route.model.trim();
                targets.push(RouteTarget {
                    id: route.id,
                    provider: Arc::clone(provider),
                    model: (!model.is_empty()).then(|| Arc::from(model)),
                    priority: route.priority,
                    weight: route.weight,
                    health,
                });
            }

            let cursor = Arc::clone(&self.cursors.entry(channel.id).or_insert_with(|| Arc::new(AtomicU64::new(0))));
            let runtime = Arc::new(ChannelRuntime {
                id: channel.id,
                name: Arc::from(channel.name),
                enabled: channel.enabled,
                system_prompt: (!channel.system_prompt.trim().is_empty()).then(|| Arc::from(channel.system_prompt)),
                injection_mode: channel.injection_mode,
                routing_mode: channel.routing_mode,
                timeout: channel.timeout,
                router: Router::new(channel.routing_mode, targets, cursor),
            });
            by_key.insert(channel.key_hash, Arc::clone(&runtime));
            by_id.insert(channel.id, runtime);
        }

        // State for routes and channels that no longer exist would otherwise
        // accumulate for the life of the process.
        self.health.retain(|route_id, _| live_routes.contains(route_id));
        self.cursors.retain(|channel_id, _| by_id.contains_key(channel_id));

        let summary = InstallSummary {
            generation: self.snapshot.load().generation + 1,
            providers: providers.len(),
            channels: by_id.len(),
            routes: live_routes.len(),
            inactive_routes,
        };
        self.snapshot.store(Arc::new(Snapshot { by_key, by_id, generation: summary.generation }));
        summary
    }

    /// Resolves the channel a presented API key belongs to. The key is hashed
    /// here; plaintext keys are never stored or compared.
    pub fn channel_for_key(&self, presented_key: &str) -> Option<Arc<ChannelRuntime>> {
        self.snapshot.load().by_key.get(&hash_api_key(presented_key)).cloned()
    }

    pub fn channel_by_id(&self, id: Uuid) -> Option<Arc<ChannelRuntime>> {
        self.snapshot.load().by_id.get(&id).cloned()
    }

    /// Every channel in the current snapshot, in no particular order.
    pub fn channels(&self) -> Vec<Arc<ChannelRuntime>> {
        self.snapshot.load().by_id.values().cloned().collect()
    }

    /// Breaker state of a route, if the route is currently active.
    pub fn route_health(&self, route_id: Uuid) -> Option<Arc<RouteHealth>> {
        self.health.get(&route_id).map(|entry| Arc::clone(entry.value()))
    }

    /// How many snapshots have been installed. Zero until the first load.
    pub fn generation(&self) -> u64 {
        self.snapshot.load().generation
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routing::monotonic_ms;

    fn provider(name: &str, kind: ProviderKind) -> ProviderSpec {
        ProviderSpec {
            id: Uuid::now_v7(),
            name: name.to_owned(),
            kind,
            base_url: None,
            api_key: Secret::new(format!("sk-{name}")),
            enabled: true,
        }
    }

    fn route(provider: &ProviderSpec, priority: i32) -> RouteSpec {
        RouteSpec {
            id: Uuid::now_v7(),
            provider_id: provider.id,
            model: String::new(),
            priority,
            weight: 50,
            enabled: true,
        }
    }

    fn channel(name: &str, key: &str, routes: Vec<RouteSpec>) -> ChannelSpec {
        ChannelSpec {
            id: Uuid::now_v7(),
            name: name.to_owned(),
            key_hash: hash_api_key(key),
            system_prompt: "You are helpful.".to_owned(),
            injection_mode: InjectionMode::Prepend,
            routing_mode: RoutingMode::RoundRobin,
            timeout: Duration::from_secs(60),
            enabled: true,
            routes,
        }
    }

    fn copy(spec: &ProviderSpec) -> ProviderSpec {
        ProviderSpec {
            id: spec.id,
            name: spec.name.clone(),
            kind: spec.kind,
            base_url: spec.base_url.clone(),
            api_key: spec.api_key.clone(),
            enabled: spec.enabled,
        }
    }

    fn provider_names(channel: &ChannelRuntime) -> Vec<String> {
        channel.router.routes().iter().map(|route| route.provider.name.to_string()).collect()
    }

    #[test]
    fn an_empty_cache_knows_no_keys() {
        let cache = StateCache::default();
        assert_eq!(cache.generation(), 0);
        assert!(cache.channel_for_key("aid_anything").is_none());
        assert!(cache.channels().is_empty());
    }

    #[test]
    fn a_channel_is_found_by_its_key_and_by_its_id() {
        let cache = StateCache::default();
        let openai = provider("openai", ProviderKind::OpenAi);
        let spec = channel("support", "aid_secret", vec![route(&openai, 0)]);
        let id = spec.id;

        let summary = cache.install(vec![openai], vec![spec]);
        assert_eq!(summary, InstallSummary { generation: 1, providers: 1, channels: 1, routes: 1, inactive_routes: 0 });

        let found = cache.channel_for_key("aid_secret").unwrap();
        assert_eq!(found.id, id);
        assert_eq!(&*found.name, "support");
        assert_eq!(found.system_prompt.as_deref(), Some("You are helpful."));
        assert!(Arc::ptr_eq(&found, &cache.channel_by_id(id).unwrap()));

        assert!(cache.channel_for_key("aid_secreT").is_none());
        assert!(cache.channel_for_key("").is_none());
    }

    #[test]
    fn routes_resolve_their_provider_endpoint_and_credential() {
        let cache = StateCache::default();
        let mut custom = provider("local", ProviderKind::Custom);
        custom.base_url = Some("http://10.0.0.5:8000/v1/".to_owned());
        let anthropic = provider("anthropic", ProviderKind::Anthropic);
        let mut pinned = route(&anthropic, 1);
        pinned.model = "  claude-opus-5-5 ".to_owned();
        let spec = channel("c", "k", vec![route(&custom, 0), pinned]);

        cache.install(vec![custom, anthropic], vec![spec]);
        let found = cache.channel_for_key("k").unwrap();
        let routes = found.router.routes();

        assert_eq!(&*routes[0].provider.base_url, "http://10.0.0.5:8000/v1");
        assert_eq!(routes[0].provider.api_key.expose(), "sk-local");
        assert_eq!(routes[0].model, None);
        assert_eq!(&*routes[1].provider.base_url, "https://api.anthropic.com/v1");
        assert_eq!(routes[1].model.as_deref(), Some("claude-opus-5-5"));
    }

    #[test]
    fn disabled_routes_and_providers_are_left_out_of_routing() {
        let cache = StateCache::default();
        let live = provider("live", ProviderKind::OpenAi);
        let mut off = provider("off", ProviderKind::Gemini);
        off.enabled = false;
        let mut unconfigured = provider("unconfigured", ProviderKind::Custom);
        unconfigured.base_url = None;
        let mut disabled_route = route(&live, 5);
        disabled_route.enabled = false;
        let dangling = RouteSpec { provider_id: Uuid::now_v7(), ..route(&live, 6) };

        let spec =
            channel("c", "k", vec![route(&off, 0), route(&unconfigured, 1), route(&live, 2), disabled_route, dangling]);
        let summary = cache.install(vec![live, off, unconfigured], vec![spec]);

        assert_eq!((summary.providers, summary.routes, summary.inactive_routes), (1, 1, 4));
        assert_eq!(provider_names(&cache.channel_for_key("k").unwrap()), ["live"]);
    }

    #[test]
    fn a_disabled_channel_is_still_recognised() {
        let cache = StateCache::default();
        let openai = provider("openai", ProviderKind::OpenAi);
        let mut spec = channel("paused", "k", vec![route(&openai, 0)]);
        spec.enabled = false;
        cache.install(vec![openai], vec![spec]);
        assert!(!cache.channel_for_key("k").unwrap().enabled);
    }

    #[test]
    fn a_blank_system_prompt_means_no_injection() {
        let cache = StateCache::default();
        let mut spec = channel("c", "k", Vec::new());
        spec.system_prompt = " \n ".to_owned();
        cache.install(Vec::new(), vec![spec]);

        let found = cache.channel_for_key("k").unwrap();
        assert_eq!(found.system_prompt, None);
        assert!(found.router.is_empty());
    }

    #[test]
    fn a_reload_swaps_everything_at_once_without_disturbing_readers() {
        let cache = StateCache::default();
        let openai = provider("openai", ProviderKind::OpenAi);
        let spec = channel("c", "old-key", vec![route(&openai, 0)]);
        cache.install(vec![copy(&openai)], vec![spec.clone()]);
        let in_flight = cache.channel_for_key("old-key").unwrap();

        // Rotate the key and edit the prompt.
        let mut edited = spec;
        edited.key_hash = hash_api_key("new-key");
        edited.system_prompt = "Changed.".to_owned();
        let summary = cache.install(vec![openai], vec![edited]);

        assert_eq!(summary.generation, 2);
        assert!(cache.channel_for_key("old-key").is_none(), "a rotated key stops working immediately");
        assert_eq!(cache.channel_for_key("new-key").unwrap().system_prompt.as_deref(), Some("Changed."));
        assert_eq!(in_flight.system_prompt.as_deref(), Some("You are helpful."), "in-flight requests keep their view");
    }

    #[test]
    fn breaker_state_and_rotation_survive_a_reload() {
        let cache = StateCache::default();
        let a = provider("a", ProviderKind::OpenAi);
        let b = provider("b", ProviderKind::Gemini);
        let spec = channel("c", "k", vec![route(&a, 0), route(&b, 1)]);
        let failing_route = spec.routes[0].id;
        cache.install(vec![copy(&a), copy(&b)], vec![spec.clone()]);

        let now = monotonic_ms();
        let before = cache.channel_for_key("k").unwrap();
        assert_eq!(before.router.plan(now), [0, 1]);
        for _ in 0..3 {
            before.router.routes()[0].health.record_failure(now);
        }

        cache.install(vec![a, b], vec![spec]);
        let after = cache.channel_for_key("k").unwrap();
        assert!(!Arc::ptr_eq(&before, &after));

        // The rotation continues from its second position, where "a" would
        // come last anyway, so plan twice to see the breaker's effect.
        assert_eq!(after.router.plan(now), [1, 0], "rotation carried on from where it was");
        assert_eq!(after.router.plan(now), [1, 0], "and the failing route is still demoted");
        assert!(!cache.route_health(failing_route).unwrap().is_available(now));
    }

    #[test]
    fn state_for_deleted_routes_and_channels_is_pruned() {
        let cache = StateCache::default();
        let a = provider("a", ProviderKind::OpenAi);
        let kept = channel("kept", "k1", vec![route(&a, 0)]);
        let removed = channel("removed", "k2", vec![route(&a, 0)]);
        let (kept_route, removed_route) = (kept.routes[0].id, removed.routes[0].id);

        cache.install(vec![copy(&a)], vec![kept.clone(), removed]);
        assert!(cache.route_health(removed_route).is_some());

        cache.install(vec![a], vec![kept]);
        assert!(cache.route_health(kept_route).is_some());
        assert!(cache.route_health(removed_route).is_none());
        assert_eq!(cache.channels().len(), 1);
        assert!(cache.channel_for_key("k2").is_none());
    }

    #[test]
    fn lookups_stay_consistent_while_snapshots_are_swapped() {
        let cache = Arc::new(StateCache::default());
        let a = provider("a", ProviderKind::OpenAi);
        let spec = channel("c", "k", vec![route(&a, 0)]);
        cache.install(vec![copy(&a)], vec![spec.clone()]);

        let readers: Vec<_> = (0..4)
            .map(|_| {
                let cache = Arc::clone(&cache);
                std::thread::spawn(move || {
                    for _ in 0..20_000 {
                        let found = cache.channel_for_key("k").expect("the key is valid in every snapshot");
                        assert_eq!(found.router.routes().len(), 1);
                    }
                })
            })
            .collect();
        for _ in 0..200 {
            cache.install(vec![copy(&a)], vec![spec.clone()]);
        }
        for reader in readers {
            reader.join().unwrap();
        }
        assert_eq!(cache.generation(), 201);
    }
}
