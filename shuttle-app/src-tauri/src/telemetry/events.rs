use super::{performance::TIMED_OPERATIONS, ERROR_CATEGORIES};
use serde_json::{Map, Value};

const LOAD_FIELDS: &[&str] = &[
    "database_size_bucket",
    "accounts_total",
    "conversation_count_bucket",
    "message_count_bucket",
    "largest_account_message_bucket",
];

const APP_EVENT_PROPS: &[(&str, &[&str])] = &[
    ("app_started", &[]),
    ("app_ready", &["duration_ms"]),
    ("app_closed", &[]),
    ("onboarding_started", &[]),
    ("onboarding_completed", &[]),
    ("account_add_completed", &["connector_type"]),
    ("account_add_failed", &["connector_type", "error_category"]),
    ("account_removed", &["connector_type"]),
    (
        "account_session_revoked",
        &["connector_type", "status", "terminate_other_sessions", "chats_deleted"],
    ),
    ("connector_sync_started", &["connector_type", "duration_ms"]),
    (
        "connector_sync_completed",
        &["connector_type", "duration_ms", "items_processed", "errors"],
    ),
    (
        "connector_sync_failed",
        &["connector_type", "duration_ms", "error_category"],
    ),
    ("connector_crashed", &["connector_type", "error_category"]),
    ("database_initialized", &["connector_count"]),
    ("database_migration_completed", &[]),
    ("database_error", &["error_category"]),
    (
        "performance_snapshot",
        &[
            "foreground",
            "sample_count",
            "cpu_avg",
            "cpu_p95",
            "memory_avg_mb",
            "memory_p95_mb",
            "sidecar_cpu_avg",
            "sidecar_memory_avg_mb",
            "sidecar_memory_p95_mb",
            "sidecar_count",
            "operation",
        ],
    ),
    ("search_used", &[]),
    (
        "command_failed",
        &["operation", "error_category", "connector_type"],
    ),
    (
        "operation_timing",
        &["operation", "count", "p50_ms", "p95_ms", "max_ms"],
    ),
];

const CONNECTOR_EVENTS: &[&str] = &["sync_started", "sync_completed", "sync_failed", "crashed"];

const CONNECTOR_TYPES: &[&str] = &[
    "whatsapp",
    "telegram",
    "signal",
    "messenger",
    "zalo",
    "instagram",
    "email",
    "workai",
];

pub fn validate_app_event(name: &str, props: &Map<String, Value>) -> Option<Map<String, Value>> {
    let (_, allowed) = APP_EVENT_PROPS.iter().find(|(event, _)| *event == name)?;
    let load_fields = match name {
        "database_initialized" | "performance_snapshot" | "operation_timing" => LOAD_FIELDS,
        _ => &[],
    };
    Some(
        props
            .iter()
            .filter(|(key, value)| {
                let key = key.as_str();
                (allowed.contains(&key) || load_fields.contains(&key)) && valid_property(key, value)
            })
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    )
}

pub fn validate_connector_telemetry(payload: &Map<String, Value>) -> Option<Map<String, Value>> {
    let event = payload.get("event").and_then(|v| v.as_str())?;
    if !CONNECTOR_EVENTS.contains(&event) {
        return None;
    }
    let connector_type = payload.get("connector_type").and_then(|v| v.as_str())?;
    if !CONNECTOR_TYPES.contains(&connector_type) {
        return None;
    }
    let mut out = Map::new();
    out.insert("event".into(), Value::String(map_connector_event(event)));
    out.insert(
        "connector_type".into(),
        Value::String(connector_type.to_string()),
    );
    for key in ["duration_ms", "items_processed", "errors"] {
        if let Some(v) = payload.get(key) {
            if let Some(n) = v.as_u64() {
                if n <= 86_400_000 {
                    out.insert(key.into(), Value::Number(n.into()));
                }
            }
        }
    }
    Some(out)
}

fn map_connector_event(event: &str) -> String {
    match event {
        "sync_started" => "connector_sync_started".into(),
        "sync_completed" => "connector_sync_completed".into(),
        "sync_failed" => "connector_sync_failed".into(),
        "crashed" => "connector_crashed".into(),
        other => other.into(),
    }
}

fn valid_property(key: &str, value: &Value) -> bool {
    let allowed = match key {
        "connector_type" => CONNECTOR_TYPES,
        "operation" => TIMED_OPERATIONS,
        "error_category" => ERROR_CATEGORIES,
        "database_size_bucket" => &["le_1mb", "le_10mb", "le_100mb", "gt_100mb"],
        "accounts_total" => &["0", "1", "2_3", "4_5", "6_10", "11_plus"],
        "conversation_count_bucket" | "message_count_bucket" | "largest_account_message_bucket" => {
            &[
                "0", "1_100", "101_1k", "1k_10k", "10k_100k", "100k_1m", "gt_1m",
            ]
        }
        "sample_count" => &["0", "1_10", "11_100", "101_1000", "1000_plus"],
        "foreground" => return value.is_boolean(),
        "cpu_avg" | "cpu_p95" | "sidecar_cpu_avg" => {
            return value.as_f64().is_some_and(|number| number >= 0.0);
        }
        // Every other registered field is an unsigned count or duration.
        _ => return value.as_u64().is_some(),
    };
    value.as_str().is_some_and(|value| allowed.contains(&value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rejects_unknown_app_event() {
        let props = Map::new();
        assert!(validate_app_event("message_sent", &props).is_none());
        assert!(validate_app_event("shuttle_installation_active", &props).is_none());
    }

    #[test]
    fn rejects_free_text_and_nested_values_under_allowed_keys() {
        let props = json!({
            "operation": "meet me at five",
            "p50_ms": { "label": "private chat" },
            "p95_ms": 30,
            "message_count_bucket": "1k_10k",
            "conversation_count_bucket": "private chat title",
            "os": "personal device",
            "$process_person_profile": true
        });
        let props = validate_app_event("operation_timing", props.as_object().unwrap()).unwrap();
        assert_eq!(
            json!(props),
            json!({ "p95_ms": 30, "message_count_bucket": "1k_10k" })
        );
    }

    #[test]
    fn accepts_connector_sync_completed() {
        let mut props = Map::new();
        props.insert("event".into(), json!("sync_completed"));
        props.insert("connector_type".into(), json!("telegram"));
        props.insert("duration_ms".into(), json!(1200));
        props.insert("items_processed".into(), json!(42));
        props.insert("account_id".into(), json!("must-not-leak"));
        let out = validate_connector_telemetry(&props).expect("valid");
        assert_eq!(out["connector_type"], "telegram");
        assert!(out.get("account_id").is_none());
    }
}
