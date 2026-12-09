//! Keeping the in-memory routing snapshot in step with PostgreSQL.
//!
//! Two paths lead to a reload:
//!
//! * An admin request calls [`AppState::reload_config`] itself before it
//!   answers, so a change is live by the time the dashboard sees "saved".
//! * Every instance also `LISTEN`s for the notifications the schema's
//!   triggers send, which covers changes made through another instance or
//!   directly in SQL.
//!
//! A reload always rebuilds the whole snapshot from one consistent read. It is
//! a few small queries on a path that runs when a human edits configuration,
//! and it cannot drift the way incremental patching can.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::Context;
use gateway_core::cache::{ChannelSpec, InstallSummary, ProviderSpec, RouteSpec};
use gateway_core::{InjectionMode, KeyVault, ProviderKind, RoutingMode};
use sqlx::postgres::PgListener;
use uuid::Uuid;

use crate::db::channels::{self, RuntimeConfig};
use crate::state::AppState;

/// The channel the schema's triggers notify on.
const NOTIFY_CHANNEL: &str = "aidigest_config";
/// One admin save touches several tables; wait this long for the burst to end.
const DEBOUNCE: Duration = Duration::from_millis(50);
const MAX_BACKOFF: Duration = Duration::from_secs(30);

impl AppState {
    /// Rebuilds the routing snapshot from the database and swaps it in.
    pub async fn reload_config(&self) -> anyhow::Result<InstallSummary> {
        // One at a time: the snapshot that is read last must also be the one
        // that is installed last.
        let _guard = self.reload_lock.lock().await;
        let config = channels::load_runtime(&self.db).await.context("could not read the routing configuration")?;
        let (providers, channel_specs) = assemble(config, &self.vault);
        let summary = self.cache.install(providers, channel_specs);
        tracing::info!(
            generation = summary.generation,
            providers = summary.providers,
            channels = summary.channels,
            routes = summary.routes,
            inactive_routes = summary.inactive_routes,
            "routing configuration loaded"
        );
        Ok(summary)
    }
}

/// Turns database rows into cache input, decrypting provider keys.
///
/// A row that cannot be used — an undecryptable key, an unknown enum value —
/// is logged and left out. Its routes become inactive; everything else keeps
/// working. Refusing the whole configuration over one bad row would turn a
/// single misconfiguration into a full outage.
pub fn assemble(config: RuntimeConfig, vault: &KeyVault) -> (Vec<ProviderSpec>, Vec<ChannelSpec>) {
    let mut providers = Vec::with_capacity(config.providers.len());
    for row in config.providers {
        let Ok(kind) = row.kind.parse::<ProviderKind>() else {
            tracing::error!(provider = %row.name, kind = %row.kind, "provider has an unknown kind; skipped");
            continue;
        };
        let api_key = match vault.open(&row.api_key_enc, row.id.as_bytes()) {
            Ok(api_key) => api_key,
            Err(error) => {
                tracing::error!(
                    provider = %row.name,
                    %error,
                    "provider key cannot be decrypted (was MASTER_KEY changed?); its routes are inactive"
                );
                continue;
            }
        };
        providers.push(ProviderSpec {
            id: row.id,
            name: row.name,
            kind,
            base_url: row.base_url,
            api_key,
            enabled: row.enabled,
        });
    }

    let mut routes_by_channel: HashMap<Uuid, Vec<RouteSpec>> = HashMap::new();
    for row in config.routes {
        routes_by_channel.entry(row.channel_id).or_default().push(RouteSpec {
            id: row.id,
            provider_id: row.provider_id,
            model: row.model,
            priority: row.priority,
            weight: u32::try_from(row.weight).unwrap_or(0),
            enabled: row.enabled,
        });
    }

    let mut channel_specs = Vec::with_capacity(config.channels.len());
    for row in config.channels {
        let parsed = (
            row.injection_mode.parse::<InjectionMode>(),
            row.routing_mode.parse::<RoutingMode>(),
            <[u8; 32]>::try_from(row.key_hash.as_slice()),
        );
        let (Ok(injection_mode), Ok(routing_mode), Ok(key_hash)) = parsed else {
            tracing::error!(channel = %row.name, "channel row is malformed; skipped");
            continue;
        };
        channel_specs.push(ChannelSpec {
            id: row.id,
            name: row.name,
            key_hash,
            system_prompt: row.system_prompt,
            injection_mode,
            routing_mode,
            timeout: Duration::from_millis(u64::try_from(row.timeout_ms).unwrap_or(120_000)),
            enabled: row.enabled,
            routes: routes_by_channel.remove(&row.id).unwrap_or_default(),
        });
    }
    (providers, channel_specs)
}

/// Reloads whenever the database announces a configuration change. Runs until
/// shutdown, reconnecting with backoff if the listening connection is lost.
pub async fn run_listener(state: AppState) {
    let mut backoff = Duration::from_secs(1);
    loop {
        let error = tokio::select! {
            result = listen(&state) => match result {
                Ok(()) => return,
                Err(error) => error,
            },
            () = state.shutdown.cancelled() => return,
        };
        tracing::warn!(error = format!("{error:#}"), retry_in = ?backoff, "configuration listener stopped");
        tokio::select! {
            () = tokio::time::sleep(backoff) => {}
            () = state.shutdown.cancelled() => return,
        }
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

async fn listen(state: &AppState) -> anyhow::Result<()> {
    let mut listener = PgListener::connect_with(&state.db).await.context("could not open a listening connection")?;
    listener.listen(NOTIFY_CHANNEL).await.context("LISTEN failed")?;
    // Anything that changed while nobody was listening is picked up here.
    state.reload_config().await?;

    loop {
        // `None` means the connection dropped and was re-established, so
        // notifications may have been missed: reload in that case as well.
        if listener.try_recv().await.context("listening connection failed")?.is_none() {
            tracing::warn!("configuration listener reconnected; reloading to catch up");
        }
        tokio::time::sleep(DEBOUNCE).await;
        while let Ok(Ok(Some(_))) = tokio::time::timeout(Duration::ZERO, listener.try_recv()).await {}

        if let Err(error) = state.reload_config().await {
            // Keep serving the previous snapshot; the next change retries.
            tracing::error!(error = format!("{error:#}"), "configuration reload failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use gateway_core::crypto::hash_api_key;

    use super::*;
    use crate::db::channels::{RuntimeChannel, RuntimeProvider, RuntimeRoute};

    fn vault(byte: u8) -> KeyVault {
        KeyVault::from_key_bytes(&[byte; 32]).unwrap()
    }

    fn provider(vault: &KeyVault, name: &str, kind: &str) -> RuntimeProvider {
        let id = Uuid::now_v7();
        RuntimeProvider {
            id,
            name: name.to_owned(),
            kind: kind.to_owned(),
            base_url: None,
            api_key_enc: vault.seal(&format!("sk-{name}"), id.as_bytes()).unwrap(),
            enabled: true,
        }
    }

    fn channel(name: &str) -> RuntimeChannel {
        RuntimeChannel {
            id: Uuid::now_v7(),
            name: name.to_owned(),
            key_hash: hash_api_key(name).to_vec(),
            system_prompt: String::new(),
            injection_mode: "append".to_owned(),
            routing_mode: "weighted".to_owned(),
            timeout_ms: 30_000,
            enabled: true,
        }
    }

    fn route(channel: &RuntimeChannel, provider: &RuntimeProvider, weight: i32) -> RuntimeRoute {
        RuntimeRoute {
            id: Uuid::now_v7(),
            channel_id: channel.id,
            provider_id: provider.id,
            model: "m".to_owned(),
            priority: 0,
            weight,
            enabled: true,
        }
    }

    #[test]
    fn rows_become_specs_with_decrypted_keys() {
        let vault = vault(7);
        let openai = provider(&vault, "openai", "openai");
        let support = channel("support");
        let routes = vec![route(&support, &openai, 70)];
        let (providers, channels) =
            assemble(RuntimeConfig { providers: vec![openai], channels: vec![support], routes }, &vault);

        assert_eq!(providers[0].api_key.expose(), "sk-openai");
        assert_eq!(providers[0].kind, ProviderKind::OpenAi);
        assert_eq!(channels[0].injection_mode, InjectionMode::Append);
        assert_eq!(channels[0].routing_mode, RoutingMode::Weighted);
        assert_eq!(channels[0].timeout, Duration::from_secs(30));
        assert_eq!(channels[0].key_hash, hash_api_key("support"));
        assert_eq!(channels[0].routes[0].weight, 70);
    }

    #[test]
    fn a_wrong_master_key_disables_providers_instead_of_crashing() {
        let sealed_with = vault(1);
        let openai = provider(&sealed_with, "openai", "openai");
        let support = channel("support");
        let routes = vec![route(&support, &openai, 100)];
        let (providers, channels) =
            assemble(RuntimeConfig { providers: vec![openai], channels: vec![support], routes }, &vault(2));

        assert!(providers.is_empty());
        assert_eq!(channels.len(), 1, "the channel still exists, with no usable provider");
    }

    #[test]
    fn a_key_moved_to_another_row_does_not_decrypt() {
        let vault = vault(3);
        let original = provider(&vault, "openai", "openai");
        let mut thief = provider(&vault, "other", "openai");
        thief.api_key_enc = original.api_key_enc.clone();
        let (providers, _) =
            assemble(RuntimeConfig { providers: vec![original, thief], channels: vec![], routes: vec![] }, &vault);
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].name, "openai");
    }

    #[test]
    fn malformed_rows_are_skipped_individually() {
        let vault = vault(4);
        let good = provider(&vault, "good", "gemini");
        let unknown_kind = provider(&vault, "bad", "telepathy");
        let fine = channel("fine");
        let mut bad_mode = channel("bad-mode");
        bad_mode.routing_mode = "random".to_owned();
        let mut bad_hash = channel("bad-hash");
        bad_hash.key_hash = vec![1, 2, 3];

        let (providers, channels) = assemble(
            RuntimeConfig {
                providers: vec![good, unknown_kind],
                channels: vec![fine, bad_mode, bad_hash],
                routes: vec![],
            },
            &vault,
        );
        assert_eq!(providers.len(), 1);
        assert_eq!(channels.len(), 1);
        assert_eq!(channels[0].name, "fine");
    }
}
