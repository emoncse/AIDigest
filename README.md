<p align="center">
  <img src="docs/images/hero.svg" alt="AIDigest: one OpenAI-compatible endpoint in front of every AI provider" width="100%" />
</p>

<p align="center">
  <img src="https://img.shields.io/badge/version-0.1.0-5B9DF0" alt="Version 0.1.0" />
  <img src="https://img.shields.io/badge/API-OpenAI--compatible-10A37F" alt="OpenAI-compatible API" />
  <img src="https://img.shields.io/badge/runs%20as-a%20systemd%20service-30D475?logo=linux&logoColor=white" alt="Runs as a systemd service" />
  <img src="https://img.shields.io/badge/PostgreSQL-16%2B-4169E1?logo=postgresql&logoColor=white" alt="PostgreSQL 16 or later" />
</p>

<p align="center">
  <img src="https://img.shields.io/badge/-Rust-000000?logo=rust&logoColor=white" alt="Rust" />
  <img src="https://img.shields.io/badge/-TypeScript-3178C6?logo=typescript&logoColor=white" alt="TypeScript" />
  <img src="https://img.shields.io/badge/-React%2019-149ECA?logo=react&logoColor=white" alt="React 19" />
  <img src="https://img.shields.io/badge/-Vite-646CFF?logo=vite&logoColor=white" alt="Vite" />
  <img src="https://img.shields.io/badge/-Tailwind%20CSS-06B6D4?logo=tailwindcss&logoColor=white" alt="Tailwind CSS" />
  <img src="https://img.shields.io/badge/-PostgreSQL-4169E1?logo=postgresql&logoColor=white" alt="PostgreSQL" />
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#calling-the-gateway">Calling the gateway</a> ·
  <a href="#configuration">Configuration</a> ·
  <a href="#running-the-service">Running the service</a> ·
  <a href="#troubleshooting">Troubleshooting</a> ·
  <a href="#development">Development</a>
</p>

> [!NOTE]
> **A native systemd service.** AIDigest is one binary with its dashboard built in. It keeps its data in the
> PostgreSQL your distribution ships, and [`deploy/install.sh`](deploy/install.sh) sets up both. No containers.

# AIDigest

Applications call one OpenAI-compatible endpoint with a channel key. Each channel decides which providers
serve its traffic (OpenAI, Anthropic, Google Gemini, OpenRouter, OmniRouter, or any OpenAI-compatible
server), in which order or proportion, what happens when one fails, and which system prompt is added.
Every request is recorded in an audit log that can be searched and inspected from the dashboard.

```text
channel key -> system prompt -> route plan -> provider -> response -> audit log
```

> One endpoint for your applications. Any provider behind it. Every request on record.

| Included          |          | What it gives you                                                                                                   |
| ----------------- | -------: | ------------------------------------------------------------------------------------------------------------------- |
| Provider adapters |  6 kinds | OpenAI, Anthropic, Google Gemini, OpenRouter, OmniRouter and any OpenAI-compatible server, translated in both directions |
| Routing modes     |        3 | Sequential (priority order), round robin, or weighted percentages, per channel                                      |
| Failover          |     Auto | The next route after a connection error, a timeout, or a 401, 402, 403, 404, 408, 429 or 5xx; a circuit breaker      |
| System prompts    |  3 modes | Put before the client's system message, after it, or in its place                                                   |
| Key vault         |  AES-GCM | Provider keys encrypted at rest and never sent back; channel keys stored only as SHA-256 hashes                    |
| Audit log         |  Batched | Every request with each attempt and the response, searchable, with a request inspector                             |
| Dashboard         |  5 views | Overview, Channels, Providers, Playground, Audit logs                                                               |
| Hot path          | In memory | One atomic pointer load and one hash lookup per request; it never waits for the database                           |

## The dashboard

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/overview-dark.png" />
    <img src="docs/images/overview-light.png" alt="Overview: requests per second, requests in flight, error rate, latency and tokens right now, and requests, errors, failovers and tokens over the last 24 hours" width="100%" />
  </picture>
</p>

<table>
<tr>
<td width="50%" valign="top">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/channel-routing-dark.png" />
    <img src="docs/images/channel-routing-light.png" alt="Channel editor: a weighted split of 50, 30 and 20 percent between OpenRouter, Google Gemini and Anthropic" width="100%" />
  </picture>
  <p align="center"><sub><strong>Channels.</strong> Routes, how traffic is shared between them, and the system prompt.</sub></p>
</td>
<td width="50%" valign="top">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/log-inspector-dark.png" />
    <img src="docs/images/log-inspector-light.png" alt="Audit log inspector: a request that failed over from a rate-limited provider to OpenAI, with the system prompt the provider received" width="100%" />
  </picture>
  <p align="center"><sub><strong>Audit logs.</strong> Every attempt of a request, the failover, and what the provider received.</sub></p>
</td>
</tr>
</table>

## Quick start

> [!NOTE]
> AIDigest runs on Linux with systemd 247 or later and keeps its data in PostgreSQL 16 or later. Building it
> takes Rust, a C compiler, Node 24 and pnpm 10.

**1. Prerequisites.** On Ubuntu 24.04 or Debian 13:

```sh
sudo apt install postgresql build-essential
# Rust from https://rustup.rs (rust-toolchain.toml selects the version),
# Node 24 from https://nodejs.org and pnpm 10 from https://pnpm.io
```

**2. Build and install**, from the repository's root:

```sh
scripts/build-release      # builds target/release/aidigest, the dashboard included
sudo deploy/install.sh     # installs it as the aidigest service and starts it
```

<details>
<summary><strong>What the installer does</strong></summary>

| Step | |
| --- | --- |
| Service user | Creates the system user `aidigest`: no home, no login shell, no password. |
| Settings | Writes `/etc/aidigest/aidigest.env` from [`deploy/aidigest.env`](deploy/aidigest.env), readable by root only, with a new random `MASTER_KEY` and `ADMIN_TOKEN`, and prints both. Only when the file does not exist yet. |
| Database | While the settings point at the local server: creates the PostgreSQL role and database `aidigest`, owned by that role. The service connects through the Unix socket, without a password. |
| Service | Installs `/usr/local/bin/aidigest` and `/etc/systemd/system/aidigest.service`, enables the service at boot and (re)starts it, waiting until it listens. If it does not start, the installer prints its log. |

Run it again to upgrade: it replaces the binary and the unit, keeps the settings, and creates nothing twice.

</details>

> [!IMPORTANT]
> Keep a copy of the `MASTER_KEY` the installer prints, or back up all of `/etc/aidigest/aidigest.env`.
> Without it, the provider keys stored in the database cannot be decrypted.

**3. Sign in.** Open <http://127.0.0.1:8787> and sign in with the `ADMIN_TOKEN` the installer printed. To see
it again:

```sh
sudo grep ^ADMIN_TOKEN= /etc/aidigest/aidigest.env
```

> [!TIP]
> On a remote server, forward the port to your machine first: `ssh -L 8787:127.0.0.1:8787 your-server`.

**4. Add a provider and a channel.**

1. **Providers:** add a provider and its API key. *Test connection* checks the key with the vendor.
2. **Channels:** create a channel, give it one or more routes (a provider and, optionally, the model to use
   there) and choose how to route between them. The channel's API key is shown once, when the channel is
   created or its key is regenerated. Copy it then.

**5. Call the gateway** with that key:

```sh
curl http://127.0.0.1:8787/v1/chat/completions \
  -H "x-api-key: $AIDIGEST_KEY" \
  -H "content-type: application/json" \
  -d '{"model": "gpt-4o-mini", "messages": [{"role": "user", "content": "Hello"}]}'
```

OpenAI SDKs work unchanged: set the base URL to `http://127.0.0.1:8787/v1` and the API key to the channel
key. The key is accepted as `x-api-key` or as `Authorization: Bearer`.

<details>
<summary><strong>Python and TypeScript, with the OpenAI SDKs</strong></summary>

```python
from openai import OpenAI

client = OpenAI(base_url="http://127.0.0.1:8787/v1", api_key="aid_...")
reply = client.chat.completions.create(
    model="gpt-4o-mini",
    messages=[{"role": "user", "content": "Hello"}],
)
print(reply.choices[0].message.content)
```

```ts
import OpenAI from 'openai'

const client = new OpenAI({ baseURL: 'http://127.0.0.1:8787/v1', apiKey: process.env.AIDIGEST_KEY })
const stream = await client.chat.completions.create({
  model: 'gpt-4o-mini',
  messages: [{ role: 'user', content: 'Hello' }],
  stream: true,
})
for await (const chunk of stream) process.stdout.write(chunk.choices[0]?.delta?.content ?? '')
```

</details>

The gateway listens on 127.0.0.1 only. Put a reverse proxy that terminates TLS in front of it, or, to accept
connections from other machines directly, set `BIND_ADDR=0.0.0.0:8787` in `/etc/aidigest/aidigest.env` and
run `sudo systemctl restart aidigest` (see [TLS and reverse proxies](#tls-and-reverse-proxies)).

## How it works

### Providers

A provider is an account with a vendor: its kind, an optional base URL, and the API key, encrypted with
`MASTER_KEY`. Requests and responses are translated to and from each vendor's format.

| Kind | Format | Default base URL |
| --- | --- | --- |
| `openai` | OpenAI | `https://api.openai.com/v1` |
| `anthropic` | Anthropic | `https://api.anthropic.com/v1` |
| `gemini` | Gemini | `https://generativelanguage.googleapis.com/v1beta` |
| `openrouter` | OpenAI | `https://openrouter.ai/api/v1` |
| `omnirouter` | OpenAI | `http://localhost:20128/v1`, where a self-hosted OmniRouter listens by default |
| `custom` | OpenAI | None: any OpenAI-compatible server, given its `base_url` |

### Channels and routes

A channel is what an application calls. It has its own API key, a system prompt, a routing mode, a timeout,
and routes. A route is a provider and, optionally, a model: a route that pins a model replaces whatever the
client asked for, and one that leaves it empty forwards the client's `model`.

| Routing mode | First attempt | Fallbacks |
| --- | --- | --- |
| `sequential` | The route with the lowest `priority` number | The others, in `priority` order |
| `round_robin` | Rotates by one route per request | The others, in rotation order |
| `weighted` | Drawn so that traffic matches the percentages | The others, largest share first |

| Injection mode | The system message the provider receives |
| --- | --- |
| `prepend` | The channel's prompt, a blank line, then the client's system message |
| `append` | The client's system message, a blank line, then the channel's prompt |
| `override` | The channel's prompt only; every system message the client sent is dropped |

Without a system message from the client, the channel's prompt becomes the system message in every mode. A
channel whose prompt is blank changes nothing, in any mode.

### Failover and the circuit breaker

A request moves on to the next route after a connection error, a timeout, or a 401, 402, 403, 404, 408, 429
or 5xx answer: those describe a broken route, and another provider can still answer. Other client errors
(400, 413, 422 and the like) go back to the client with the provider's status, message and error code, since
every provider would refuse the same request. A stream is committed to the provider that sends the first event. The channel's `timeout_ms` applies to each
attempt: how long a provider may take to answer or, when streaming, to send its first token, and then the
longest pause between tokens.

After `BREAKER_FAILURE_THRESHOLD` (3) consecutive failures, a route is tried after the healthy ones for
`BREAKER_COOLDOWN_MS` (30 seconds). It is demoted, never removed: a channel with a single route still uses it.

### A request, step by step

```text
POST /v1/chat/completions
  1. key       hash the channel key, look it up in the in-memory configuration snapshot
  2. prompt    apply the channel's system prompt
  3. plan      order the routes: by priority, by rotation or by weighted draw; open breakers last
  4. attempt   translate for the vendor and send; on a failover-class failure, try the next route
  5. respond   translate the answer back; a stream is committed to the provider that sends first
  6. record    queue the audit event; a background task writes queued events in batches
```

The snapshot is an immutable value behind an atomic pointer, which admin changes replace whole. Changes made
through any instance, or directly in SQL, reach the others through PostgreSQL notifications.

## Calling the gateway

| Endpoint | |
| --- | --- |
| `POST /v1/chat/completions` | Chat completion in OpenAI's request format. With `"stream": true` the answer arrives as server-sent events. |
| `GET /v1/models` | The models the channel's routes pin, in OpenAI's list format. |

**Response headers.** Chat completion responses carry `x-request-id`, the id of their audit record (a missing
or unknown key gets one too, but no record): paste it into *Audit logs* to see the request, each attempt and
the response. Proxied responses also carry `x-aidigest-provider`, `x-aidigest-model` and
`x-aidigest-attempts` unless `EXPOSE_ROUTING_HEADERS` is off.

**Errors** use OpenAI's envelope, `{"error": {"message", "type", "code", "param"}}`:

| Status | `code` | When |
| --- | --- | --- |
| 401 | `missing_api_key`, `invalid_api_key` | No key, or a key that belongs to no channel |
| 403 | `channel_disabled` | The channel is disabled |
| 400 | `invalid_request`, `unreadable_body` | The body is not a chat completion request or has no messages, or could not be read |
| 413 | `payload_too_large` | The body is larger than `MAX_REQUEST_BODY_BYTES` |
| 408 | `request_timeout` | The body took more than 120 seconds to arrive |
| 400 | `model_required` | The request names no model and the channel's routes pin none |
| 400 | `unsupported_request` | No route can carry the request in its provider's format, such as a content type that format lacks |
| 503 | `no_routes` | The channel has no usable route: none is enabled, or their providers are disabled or have a key that cannot be decrypted |
| 429 | `upstream_rate_limited` | Every route was rate limited |
| 504 | `upstream_timeout` | Every route failed, the last one by timing out |
| 502 | `all_providers_failed` | Every route failed otherwise |
| 4xx | the provider's own, or `upstream_rejected` | A provider refused the request itself (400, 413, 422 and the like): its status and message are passed on |

A stream that fails after it has started can no longer change its status. It ends with an error event
(`stream_truncated`, `upstream_stream_error` or `upstream_idle_timeout`) instead of `data: [DONE]`, so a partial
answer cannot pass for a complete one.

## Admin API

The dashboard is a client of the admin API under `/api/admin`. Scripts can use it with the admin token as a
bearer token:

```sh
ADMIN="Authorization: Bearer $ADMIN_TOKEN"

# A provider. base_url may be left out for the vendors' public endpoints.
curl -s http://127.0.0.1:8787/api/admin/providers -H "$ADMIN" -H 'content-type: application/json' \
  -d '{"name": "OpenAI", "kind": "openai", "api_key": "sk-...", "enabled": true}'

# A channel routing to it. The response contains the channel's api_key, once.
curl -s http://127.0.0.1:8787/api/admin/channels -H "$ADMIN" -H 'content-type: application/json' \
  -d '{"name": "Support assistant", "routing_mode": "sequential", "injection_mode": "prepend",
       "system_prompt": "You are a helpful support assistant.", "timeout_ms": 60000, "enabled": true,
       "routes": [{"provider_id": "<provider id>", "model": "gpt-4o-mini", "priority": 0, "weight": 0, "enabled": true}]}'
```

| Resource | Endpoints |
| --- | --- |
| Providers | `GET`, `POST /providers`; `GET`, `PUT`, `DELETE /providers/{id}`; `GET /providers/{id}/models`; `POST /providers/test` |
| Channels | `GET`, `POST /channels`; `GET`, `PUT`, `DELETE /channels/{id}`; `POST /channels/{id}/regenerate-key` |
| Audit logs | `GET /logs` (search, paginated); `GET /logs/{id}` |
| Statistics | `GET /stats/overview?window=1h\|6h\|24h\|7d`; `GET /events` (live metrics, server-sent events) |
| Other | `GET /meta`; `POST /playground/{channel_id}/chat/completions` |
| Session | `POST /auth/login`, `POST /auth/logout`, `GET /auth/session` (the dashboard's cookie session) |

Provider kinds, routing modes and injection modes take the values listed under [How it works](#how-it-works).

## Configuration

The service reads its settings from `/etc/aidigest/aidigest.env`, which the installer creates from
[`deploy/aidigest.env`](deploy/aidigest.env) and never overwrites; that file describes every setting. Edit it
as root, for example with `sudoedit /etc/aidigest/aidigest.env`, and apply the change with
`sudo systemctl restart aidigest`. Three settings are required, and the installer fills them in:

| Variable | |
| --- | --- |
| `DATABASE_URL` | PostgreSQL connection string. The installer's reaches the local server through its Unix socket as the `aidigest` user, which needs no password. |
| `MASTER_KEY` | 32 random bytes, base64 or hex: `openssl rand -base64 32`. Encrypts provider keys. |
| `ADMIN_TOKEN` | At least 16 characters: `openssl rand -hex 24`. Signs you in to the dashboard and the admin API. |

> [!IMPORTANT]
> Back up `MASTER_KEY` with the database. Provider keys cannot be decrypted without it: if it changes, the
> affected providers show that their key must be entered again, and their routes stay inactive until it is.

<details>
<summary><strong>Every other setting, with its default</strong></summary>

| Setting | Default | |
| --- | --- | --- |
| **Listener** | | |
| `BIND_ADDR` | `127.0.0.1:8787` | Address and port to listen on. |
| `TLS_CERT_PATH`, `TLS_KEY_PATH` | unset | PEM certificate chain and private key, to serve HTTPS directly. Both or neither. |
| `MAX_REQUEST_BODY_BYTES` | `33554432` (32 MiB) | Largest request body accepted. |
| `SHUTDOWN_GRACE_SECS` | `30` | Seconds requests in flight get to finish when the service stops, 0 to 600. |
| `LOG_FORMAT` | `pretty` | The process log: `pretty`, a line of text per event, or `json`. |
| `RUST_LOG` | `info,sqlx=warn,hyper=warn,h2=warn,rustls=warn` | Log filter. `info,tower_http=debug` adds a line per HTTP request. |
| **Browsers and proxies** | | |
| `CORS_ALLOWED_ORIGINS` | unset | Origins browser apps may call `/v1` from: `*`, or a comma-separated list. Unset, no CORS headers are sent. |
| `TRUST_PROXY_HEADERS` | `false` | Believe `X-Forwarded-For` (its last entry), `X-Forwarded-Proto` and `X-Forwarded-Host`. Only when every request arrives through a proxy that sets them. |
| `ADMIN_COOKIE_SECURE` | unset | Forces the `Secure` attribute of the session cookie on or off. Unset, it is set for requests that arrived over HTTPS. |
| `ADMIN_SESSION_TTL_SECS` | `43200` (12 hours) | Lifetime of a dashboard session, 60 seconds to 30 days. |
| `EXPOSE_ROUTING_HEADERS` | `true` | Adds `x-aidigest-provider`, `x-aidigest-model` and `x-aidigest-attempts` to proxied responses. Off, error messages do not name providers either, and `/v1/models` lists every model as owned by `aidigest`. |
| **Upstream providers** | | |
| `UPSTREAM_CONNECT_TIMEOUT_MS` | `10000` | Time allowed to open a connection to a provider. Each attempt as a whole is limited by its channel's timeout. |
| `UPSTREAM_POOL_IDLE_TIMEOUT_SECS` | `90` | How long idle provider connections are kept for reuse. |
| `SSE_KEEP_ALIVE_SECS` | `15` | A stream that stays silent this long gets an SSE comment, so proxies do not cut a slow answer. |
| `BREAKER_FAILURE_THRESHOLD` | `3` | Consecutive failures that move a route to the back of the plan. `0` turns the breaker off. |
| `BREAKER_COOLDOWN_MS` | `30000` | How long a failing route stays at the back. |
| **Database and audit log** | | |
| `DB_MAX_CONNECTIONS` | `10` | Size of the PostgreSQL connection pool. |
| `RUN_MIGRATIONS` | `true` | Apply pending migrations at startup. Turn off to run them separately. |
| `LOG_RETENTION_DAYS` | `30` | Days of audit logs to keep. `0` keeps them forever. |
| `LOG_QUEUE_CAPACITY` | `8192` | Audit events waiting for the database. When the queue is full, new events are dropped and counted rather than slowing requests down. |
| `LOG_BATCH_SIZE` | `100` | The writer inserts a batch when it has this many events... |
| `LOG_FLUSH_INTERVAL_MS` | `500` | ...or when this many milliseconds have passed, whichever comes first. |
| `LOG_MAX_BODY_BYTES` | `262144` (256 KiB) | Request and response bodies larger than this are stored truncated. |

</details>

Started from a shell rather than by systemd, the gateway reads the same settings from its environment and
from a `.env` file in its working directory (see [Development](#development)).

## Running the service

| Installed | |
| --- | --- |
| `/usr/local/bin/aidigest` | The gateway, with the dashboard built in. |
| `/etc/systemd/system/aidigest.service` | The unit, a copy of [`deploy/aidigest.service`](deploy/aidigest.service). |
| `/etc/aidigest/aidigest.env` | Settings and secrets, readable by root only. |
| PostgreSQL role and database `aidigest` | Providers, channels and audit logs. |
| System user `aidigest` | The account the service runs as. |

The gateway writes no files: its log goes to the journal, with priorities, so `-p warning` finds what matters.

```sh
systemctl status aidigest            # state, and the address it listens on
journalctl -u aidigest -f            # follow the log
journalctl -u aidigest -p warning    # warnings and errors only
sudo systemctl restart aidigest      # after a change to the settings
```

**Upgrades.** Build the new version with `scripts/build-release` and run `sudo deploy/install.sh` again. It
replaces the binary and the unit, keeps the settings, and restarts the service, which applies any new
database migrations as it starts. New connections are refused during the restart: from the moment the old
process stops accepting them to let requests in flight finish, until the new one listens.

**Starting and stopping.** The unit is of `Type=notify`: `systemctl start` and `restart` return once the
gateway listens, and fail if it exits first.

| Event | What systemd does |
| --- | --- |
| Crash | Starts it again 5 seconds later. |
| Database unreachable at startup | The start fails after about 10 seconds; systemd keeps trying, 5 seconds apart. |
| Invalid settings | The gateway exits with status 2 and stays down until they are fixed and it is restarted; the journal says what is wrong. |
| Stop or restart | The gateway stops accepting connections, gives requests in flight `SHUTDOWN_GRACE_SECS` (30) to finish, then stores the queued audit records for up to 15 seconds. The unit allows 60 seconds; given a longer grace period, the gateway asks systemd for the extra time itself. |

**Sandbox.** The service runs as the unprivileged `aidigest` user with a read-only view of the system and a
system call filter; `systemd-analyze security aidigest` explains each setting. The gateway needs nothing
more: it listens on a TCP port, calls providers over the network, and reaches PostgreSQL through a Unix socket
or over TCP.

<details>
<summary><strong>What the unit restricts</strong></summary>

| Restriction | Settings in the unit |
| --- | --- |
| No privileges, and no way to gain any | `User=aidigest`, `CapabilityBoundingSet=`, `AmbientCapabilities=`, `NoNewPrivileges=yes`, `RestrictSUIDSGID=yes` |
| A read-only system, no home directories, a private `/tmp` | `ProtectSystem=strict`, `ProtectHome=yes`, `PrivateTmp=yes` |
| No devices, kernel settings, clock or hostname | `PrivateDevices=yes`, `ProtectKernelTunables=yes`, `ProtectKernelModules=yes`, `ProtectKernelLogs=yes`, `ProtectControlGroups=yes`, `ProtectClock=yes`, `ProtectHostname=yes` |
| Only its own processes in `/proc` | `ProtectProc=invisible`, `ProcSubset=pid` |
| Only the system calls and sockets a network service uses | `SystemCallFilter=@system-service`, `SystemCallFilter=~@privileged @resources`, `SystemCallErrorNumber=EPERM`, `SystemCallArchitectures=native`, `RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6`, `RestrictNamespaces=yes`, `RestrictRealtime=yes`, `LockPersonality=yes`, `MemoryDenyWriteExecute=yes` |
| Nothing left behind, nothing readable by others | `RemoveIPC=yes`, `UMask=0077` |

</details>

**Changes to the unit** belong in a drop-in, which upgrades leave alone: `sudo systemctl edit aidigest`
creates one under `/etc/systemd/system/aidigest.service.d/`. The next installation replaces any edit to the
unit file itself.

**Another database server.** Set `DATABASE_URL` in `/etc/aidigest/aidigest.env` and run the installer again:
it leaves databases elsewhere alone. On a machine without PostgreSQL, the installer's first run writes that
file and stops at the database, which is the moment to do so. The database must exist and belong to the role
in the URL: the gateway creates its tables in it.

**Building elsewhere.** Copy `target/release/aidigest` to the server along with the `deploy` directory, and
run `sudo deploy/install.sh /path/to/aidigest` there. The binary needs a glibc at least as new as the build
machine's, so build on the server's distribution release, or an older one.

**Health.** Monitoring can poll either endpoint:

| Endpoint | |
| --- | --- |
| `GET /healthz` | Answers 200 `{"status": "ok"}` while the process serves. |
| `GET /readyz` | Also checks the database: 200 with `"status": "ready"`, or 503 with `"status": "degraded"` while it is unreachable. Requests are still routed from memory meanwhile, but configuration changes and audit records cannot be saved. |

**Several instances** can share one database. They must share `MASTER_KEY` and `ADMIN_TOKEN`. A
configuration change made through any of them, or directly in SQL, reaches the others through PostgreSQL
notifications. Circuit breakers, round-robin positions, live metrics and dashboard logouts are kept per
instance.

**Audit log.** Request and response bodies are stored, truncated past `LOG_MAX_BODY_BYTES`, and deleted
after `LOG_RETENTION_DAYS` (30). Of the request headers only the user agent is kept, so the keys they carry
stay out of the log. If the database falls behind, new records are dropped once `LOG_QUEUE_CAPACITY` are
waiting, and the dashboard counts them.

## TLS and reverse proxies

Either put a reverse proxy in front and set `TRUST_PROXY_HEADERS=true` (only if every request goes through
it), or let the gateway serve HTTPS itself.

<details>
<summary><strong>HTTPS from the gateway itself</strong></summary>

The service's user cannot read private keys where they usually live, so let systemd hand them over: run
`sudo systemctl edit aidigest` and add

```ini
[Service]
LoadCredential=tls-cert:/etc/letsencrypt/live/gateway.example.com/fullchain.pem
LoadCredential=tls-key:/etc/letsencrypt/live/gateway.example.com/privkey.pem
Environment=TLS_CERT_PATH=%d/tls-cert TLS_KEY_PATH=%d/tls-key
```

When the service starts, systemd copies both files into a directory only the service can read, which `%d`
names (systemd 251 or later). Restart the service after each renewal; with certbot, through a deploy hook:
`--deploy-hook "systemctl restart aidigest"`. Leave `TLS_CERT_PATH` and `TLS_KEY_PATH` unset in
`aidigest.env`, where they would take precedence. HTTP/2 is negotiated over TLS.

To listen on port 443, or any port below 1024, set it in `BIND_ADDR` and add to the drop-in:

```ini
AmbientCapabilities=CAP_NET_BIND_SERVICE
CapabilityBoundingSet=CAP_NET_BIND_SERVICE
```

</details>

**Behind a reverse proxy**, forward the original `Host` header, or `X-Forwarded-Host` with
`TRUST_PROXY_HEADERS=true`: the dashboard's changes are refused when their `Origin` does not match the host.
Streamed responses carry `X-Accel-Buffering: no`, which keeps nginx from buffering them; other proxies may
need buffering turned off for `/v1`. Allow responses enough time, too: a channel may try several providers,
each for up to its `timeout_ms`, before it answers.

> [!WARNING]
> The dashboard and `/api/admin` share the port with `/v1`. When applications reach the gateway from the
> internet, consider allowing everything but `/v1` only from your own network at the proxy. Browser apps on
> other origins need `CORS_ALLOWED_ORIGINS`; without it the gateway sends no CORS headers.

## Security

- **Provider keys** are encrypted with AES-256-GCM under `MASTER_KEY` and are write-only: neither the admin
  API nor the dashboard ever sends one back.
- **Channel keys** are shown once and stored only as SHA-256 hashes, with a visible prefix to tell them apart.
- **The admin token** signs in to the dashboard, which keeps a session cookie and never stores the token or a
  channel key in the browser. Dashboard changes must come from the gateway's own origin, and failed sign-ins
  are logged as warnings with the client address.
- **The audit log** keeps request and response bodies but, of the request headers, only the user agent.
- **The service** listens on 127.0.0.1 unless told otherwise, sends no CORS headers unless told to, runs in
  the sandbox above, and reads its secrets from a file only root can read.

## Troubleshooting

<details>
<summary><strong>The service does not start, or the installer says it did not</strong></summary>

`systemctl status aidigest` and `journalctl -u aidigest -n 50 --no-pager` say why. Exit status 2 means invalid
settings: the journal names the setting; fix it in `/etc/aidigest/aidigest.env` and restart. A start that
fails with `could not connect to PostgreSQL` is retried every few seconds until the database answers; one
that fails with `could not listen on` names an address that is taken, or a port below 1024 without the
capability (see [TLS and reverse proxies](#tls-and-reverse-proxies)).

</details>

<details>
<summary><strong>"Start request repeated too quickly"</strong></summary>

systemd refuses a sixth start within 10 seconds, which a run of manual restarts can reach. Clear it and start
again:

```sh
sudo systemctl reset-failed aidigest && sudo systemctl start aidigest
```

</details>

<details>
<summary><strong>install.sh: cannot reach a PostgreSQL server on this machine</strong></summary>

Install one (`sudo apt install postgresql`) and run the installer again, or point `DATABASE_URL` in
`/etc/aidigest/aidigest.env` at another server; the installer has already written that file.

</details>

<details>
<summary><strong>Port 8787 is already in use</strong></summary>

Set `BIND_ADDR` to another address in `/etc/aidigest/aidigest.env` and restart, or, when running from source
next to the installed service, in `.env`.

</details>

<details>
<summary><strong>A provider says its key must be entered again</strong></summary>

The key was encrypted under another `MASTER_KEY`: the setting changed, or instances sharing the database do
not share it. Restore the original `MASTER_KEY`, or enter the key again under *Providers*. Until then the
provider's routes are inactive.

</details>

<details>
<summary><strong>Requests fail with 503 no_routes or 400 model_required</strong></summary>

`no_routes`: the channel has no route it can use. Enable a route, its provider, or re-enter the provider's
key. `model_required`: the request names no model and no route pins one. Send `model`, or pin one on the
route.

</details>

<details>
<summary><strong>The dashboard refuses changes behind a reverse proxy</strong></summary>

The gateway compares each change's `Origin` with the host. Forward the original `Host` header, or set
`X-Forwarded-Host` at the proxy and `TRUST_PROXY_HEADERS=true` in the settings.

</details>

<details>
<summary><strong>Streamed answers arrive all at once</strong></summary>

A proxy is buffering them. nginx honours the `X-Accel-Buffering: no` header streamed responses carry; for
other proxies, turn response buffering off for `/v1`.

</details>

<details>
<summary><strong>/readyz answers 503</strong></summary>

The database cannot be reached. Requests are still routed from memory, but configuration changes and audit
records cannot be saved until it is back: check PostgreSQL with `systemctl status postgresql`, or the server
`DATABASE_URL` names.

</details>

## Uninstall

Stop the service and delete what the installer installed:

```sh
sudo systemctl disable --now aidigest
sudo rm -rf /usr/local/bin/aidigest /etc/systemd/system/aidigest.service /etc/systemd/system/aidigest.service.d
sudo systemctl daemon-reload
```

That keeps the data and the settings. To delete them as well:

```sh
sudo -u postgres dropdb aidigest
sudo -u postgres dropuser aidigest
sudo rm -r /etc/aidigest
sudo userdel aidigest
```

## Development

Development takes the tools the build needs, plus a local PostgreSQL 16 or later for the compile-time query
checks and the tests. One script sets up the rest:

```sh
scripts/dev-db                          # .env, your PostgreSQL role, and a fresh aidigest_dev
```

On its first run it writes `.env` from `.env.example` with a new random `MASTER_KEY` and `ADMIN_TOKEN`, which
it prints, and creates your PostgreSQL role, allowed to create databases (it asks for your sudo password).
Every run recreates `aidigest_dev`, the database `DATABASE_URL` names, and applies the migrations, which is
why that `.env` sets `RUN_MIGRATIONS=false` for the gateway.

Then:

```sh
cargo build
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all

pnpm --dir web-admin install
pnpm --dir web-admin build              # the bundle the gateway embeds
pnpm --dir web-admin typecheck
pnpm --dir web-admin lint
```

`cargo run -p gateway-server` starts the gateway with the settings in `.env`, on 127.0.0.1:8787; if the
service runs on the same machine, it holds that port, so set `BIND_ADDR=127.0.0.1:8788` in `.env`. A debug
build reads the dashboard from `web-admin/dist` on disk, so `pnpm build` is enough to see a change; a release
build embeds it at compile time. For hot reload, run Vite, which forwards API calls to the gateway on
127.0.0.1:8787 (or the address in `AIDIGEST_DEV_GATEWAY`):

```sh
pnpm --dir web-admin dev
```

### Running tests

```sh
cargo test --workspace                  # unit tests, and integration tests that create a database each
pnpm --dir web-admin test               # the dashboard's tests
```

### Queries

Queries are checked against the database at compile time: against `aidigest_dev` while `DATABASE_URL` is
set, as `.env` does, or, with `SQLX_OFFLINE=true`, against the metadata in `.sqlx/`, which is how
`scripts/build-release` builds without a database. After changing a query, refresh that metadata with
`cargo sqlx prepare --workspace -- --all-targets`, or without sqlx-cli:

```sh
cargo clean -p gateway-core -p gateway-server   # so that every query is checked again
rm -rf .sqlx && mkdir .sqlx
SQLX_OFFLINE_DIR="$PWD/.sqlx" cargo check --workspace --all-targets
```

## What's inside

```text
aidigest/
|-- crates/
|   |-- gateway-core/       # domain model, provider adapters, routing, prompt injection,
|   |                       # encryption and the configuration snapshot; no I/O
|   |-- gateway-server/     # the aidigest binary: HTTP server, /v1 proxy, admin API,
|                           # audit-log writer, embedded dashboard
|-- web-admin/              # the dashboard: React 19, TypeScript, Vite, Tailwind CSS, shadcn/ui, Recharts
|-- migrations/             # PostgreSQL schema, applied by the gateway at startup
|-- .sqlx/                  # query metadata for builds without a database
|-- deploy/
|   |-- aidigest.service    # the systemd unit
|   |-- aidigest.env        # the settings template, every setting described
|   |-- install.sh          # installs or upgrades the service
|-- scripts/
|   |-- build-release       # builds target/release/aidigest, the dashboard included
|   |-- dev-db              # (re)creates the development database
|-- docs/images/            # the pictures in this README
```

## Requirements

| Component | Version | |
| --- | --- | --- |
| Linux with systemd | 247 or later | 251 or later for the TLS recipe's `%d` |
| PostgreSQL | 16 or later | |
| Rust | 1.100.1 | Pinned in `rust-toolchain.toml`, which rustup follows |
| C compiler | any | For the cryptography crates; `build-essential` on Debian and Ubuntu |
| Node.js | 24 | Builds the dashboard |
| pnpm | 10 | |

## Links

- **Settings reference:** [`deploy/aidigest.env`](deploy/aidigest.env)
- **The systemd unit:** [`deploy/aidigest.service`](deploy/aidigest.service)
- **The installer:** [`deploy/install.sh`](deploy/install.sh)
- **Release build:** [`scripts/build-release`](scripts/build-release)
- **Development database:** [`scripts/dev-db`](scripts/dev-db)
- **Database schema:** [`migrations/001_init.sql`](migrations/001_init.sql)
