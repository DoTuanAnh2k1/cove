# Telemetry Event Reference

Shuttle uses a **typed, allowlisted** telemetry registry. Application code should call `$lib/telemetry` (frontend) or the Rust `TelemetryManager` — never PostHog SDKs directly.

Telemetry is **opt-in** via Settings → Privacy → Anonymous diagnostics:

| Toggle | Backend | When enabled |
| --- | --- | --- |
| Crash reports | PostHog | Rust panics and frontend unhandled exceptions (safe categories only) |
| Usage diagnostics | PostHog | Product/performance events (batched ~30s) |

Both default to **off**.

## Privacy guarantees

Never collected:

- Message text or previews
- Contact names, phone numbers, emails, usernames
- Account/conversation/message IDs
- Credentials, tokens, cookies, QR payloads
- Hostname, OS username, home directory paths

Context on usage and crash reports:

- `product`, `app`, `platform`, `app_version`, `build_channel`, `release`, `git_commit`
- `os`, `architecture`, `cpu_core_bucket`, `ram_bucket`
- `environment` (`testing` or `production`)

Each usage or crash event has its own random UUIDv4. Error reports contain a fixed error category, a crate-relative Rust panic location when available, and the context above. Shuttle discards panic payloads, frontend error messages, and stack traces before sending. Panic delivery is best-effort. Shuttle disables session replay and automatic interaction capture. The Rust event registry checks both property names and types, and accepts only predefined values for string properties.

Every event sets `$process_person_profile: false` and `$geoip_disable: true`. PostHog still receives the network request IP. Enable **Discard client IP data** in the PostHog project settings to keep the IP out of stored events.

## Monthly active installations

With usage diagnostics enabled, Shuttle sends a separate `shuttle_installation_active` event carrying `month` (UTC `YYYY-MM`) and `environment`. It randomly generates a count ID on the first report for a month, keeps it across retries and restarts, and generates a new ID for the next month. It stores one record per build environment in `app_meta`. The count ID never appears on performance or crash events.

Use a PostHog SQL insight to count distinct IDs for each month:

```sql
SELECT properties.month AS utc_month, uniqExact(distinct_id) AS active_installations
FROM events
WHERE event = 'shuttle_installation_active'
  AND properties.environment = 'production'
GROUP BY utc_month
ORDER BY utc_month DESC
```

The count covers installations that opted in and reached PostHog. A reinstall that resets local data can count again in the same month. Restoring a copy of the same app data to another machine can make both count as one.

## App events

| Event | Allowed properties |
| --- | --- |
| `app_started` | *(global context only)* |
| `app_ready` | `duration_ms` |
| `app_closed` | — |
| `onboarding_started` | — |
| `onboarding_completed` | — |
| `account_add_completed` | `connector_type` |
| `account_add_failed` | `connector_type`, `error_category` |
| `account_removed` | `connector_type` |
| `connector_sync_started` | `connector_type`, `duration_ms` |
| `connector_sync_completed` | `connector_type`, `duration_ms`, `items_processed`, `errors` |
| `connector_sync_failed` | `connector_type`, `duration_ms`, `error_category` |
| `connector_crashed` | `connector_type`, `error_category` |
| `database_initialized` | `database_size_bucket`, `accounts_total`, `connector_count` |
| `database_migration_completed` | — |
| `database_error` | `error_category` |
| `performance_snapshot` | `foreground`, `sample_count`, `cpu_avg`, `cpu_p95`, `memory_avg_mb`, `memory_p95_mb` (Shuttle itself), `sidecar_cpu_avg`, `sidecar_memory_avg_mb`, `sidecar_memory_p95_mb`, `sidecar_count` (its helper programs), optional `operation`, plus the load buckets below |
| `search_used` | — |
| `command_failed` | `operation`, `error_category`, `connector_type` |
| `operation_timing` | `operation` (`chat_list`, `chat_open`, `search_chats`, `search_messages`), `count`, `p50_ms`, `p95_ms`, `max_ms`, plus the load buckets below |

## Load buckets

`performance_snapshot`, `operation_timing` and `database_initialized` carry ranges that describe the load, so a slow number can be read against it. They are ranges, never counts.

| Field | Values |
| --- | --- |
| `accounts_total` | `0`, `1`, `2_3`, `4_5`, `6_10`, `11_plus` |
| `conversation_count_bucket`, `message_count_bucket`, `largest_account_message_bucket` | `0`, `1_100`, `101_1k`, `1k_10k`, `10k_100k`, `100k_1m`, `gt_1m` |
| `database_size_bucket` | `le_1mb`, `le_10mb`, `le_100mb`, `gt_100mb` |

Timings use the last 200 calls per operation and are sent as one summary per operation alongside the next performance snapshot. CPU percentages are rounded to one decimal place. Only the four listed operation names are recorded.

See [PRIVACY.md](../PRIVACY.md) for the user-facing policy.

## Connector telemetry protocol

Sidecars may emit one line on stdout:

```json
{
  "type": "telemetry",
  "event": "sync_completed",
  "connector_type": "telegram",
  "duration_ms": 3821,
  "items_processed": 1421,
  "errors": 0
}
```

Allowed connector events: `sync_started`, `sync_completed`, `sync_failed`, `crashed`.

The Rust host validates and maps these to app events before forwarding.

## Performance cadence

| Mode | Sample interval | Snapshot send interval |
| --- | --- | --- |
| Foreground | 60s | 15 minutes |
| Background | 180s | 30 minutes |

When usage diagnostics are disabled, the sampler sleeps and queues are cleared.

## Environment configuration

Values resolve in this order: **process env** → **`.env` file** (local) → **compile-time baked values** (CI production/testing builds).

| Variable | Purpose |
| --- | --- |
| `POSTHOG_API_KEY` | PostHog project ingestion token (not a personal API key). In CI it comes from the repository variable `POSTHOG_PROJECT_TOKEN` |
| `POSTHOG_HOST` | PostHog ingest host (default `https://eu.i.posthog.com` (EU Cloud)) |
| `SHUTTLE_BUILD_CHANNEL` | `testing` or `production` |
| `SHUTTLE_GIT_COMMIT` | Optional release metadata |

### Local testing

```bash
cp .env.example .env
# fill POSTHOG_API_KEY with the testing project ingestion token
```

`SHUTTLE_BUILD_CHANNEL=testing` is the default in `.env.example`. The app loads `.env` from the repo root (or `shuttle-app/`) at startup. Do not commit `.env`.

PostHog events receive an **environment** of `testing` or `production` from `SHUTTLE_BUILD_CHANNEL`. Use a separate testing project if available.

### PostHog: keep testing out of production

1. Create two PostHog projects:
   - **Shuttle testing**
   - **Shuttle production**
2. Put the **testing** project API key in `.env`.
3. Put the **production** project API key in the GitHub `production` environment.
4. Filter by the `environment` property if you need to separate builds within a single project. Batched usage reports also retain `$environment` for existing insights.

Do **not** reuse the production PostHog key in `.env`.

### GitHub production / testing

Create GitHub Environments named **`production`** and **`testing`**, each with its own project ingestion token:

- `POSTHOG_API_KEY`
- `POSTHOG_HOST` (optional)

The release workflow uses:

| Trigger | GitHub Environment | `SHUTTLE_BUILD_CHANNEL` |
| --- | --- | --- |
| Push to `main` | `production` | `production` |
| Tag `v*` | `production` | `production` |
| Manual `workflow_dispatch` | chosen in the UI (default `testing`) | same as environment |

Those secrets are passed into `tauri build` and **baked into the binary**, so installed apps do not need a `.env` file. Users still must enable Settings → Privacy toggles.

See also [telemetry-implementation-plan.md](telemetry-implementation-plan.md).
