use super::posthog_payload;
use crate::db::Database;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use uuid::Uuid;

#[derive(Serialize, Deserialize)]
pub(super) struct MonthlyPresence {
    month: String,
    id: Uuid,
    pub(super) sent: bool,
}

impl MonthlyPresence {
    pub(super) fn load(db: &Database, environment: &str, month: &str) -> Option<Self> {
        let key = format!("telemetry_monthly_presence_{environment}");
        if let Some(stored) = db.get_app_meta(&key).ok()? {
            if let Ok(presence) = serde_json::from_str::<Self>(&stored) {
                if presence.month == month {
                    return Some(presence);
                }
            }
        }
        let presence = Self {
            month: month.to_owned(),
            id: Uuid::new_v4(),
            sent: false,
        };
        // Persist before sending so a retry after restart counts the same installation.
        presence.persist(db, environment)?;
        Some(presence)
    }

    pub(super) fn payload(&self, environment: &str) -> Value {
        posthog_payload(
            "shuttle_installation_active",
            self.id,
            Map::from_iter([
                ("month".into(), json!(self.month)),
                ("environment".into(), json!(environment)),
            ]),
        )
    }

    pub(super) fn mark_sent(&mut self, db: &Database, environment: &str) {
        self.sent = true;
        let _ = self.persist(db, environment);
    }

    fn persist(&self, db: &Database, environment: &str) -> Option<()> {
        let key = format!("telemetry_monthly_presence_{environment}");
        db.set_app_meta(&key, &serde_json::to_string(self).ok()?)
            .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monthly_count_id_survives_restart_and_rotates_across_months_and_environments() {
        let dir = tempfile::tempdir().unwrap();
        let payload = {
            let db = Database::open(dir.path()).unwrap();
            let presence = MonthlyPresence::load(&db, "production", "2026-12").unwrap();
            assert!(!presence.sent);
            presence.payload("production")
        };
        let db = Database::open(dir.path()).unwrap();
        let mut retried = MonthlyPresence::load(&db, "production", "2026-12").unwrap();
        assert!(!retried.sent);
        assert_eq!(payload, retried.payload("production"));
        retried.mark_sent(&db, "production");
        assert!(
            MonthlyPresence::load(&db, "production", "2026-12")
                .unwrap()
                .sent
        );
        assert_eq!(
            payload["properties"],
            json!({
                "month": "2026-12",
                "environment": "production",
                "$process_person_profile": false,
                "$geoip_disable": true,
            })
        );
        for (environment, month) in [("testing", "2026-12"), ("production", "2027-01")] {
            let next = MonthlyPresence::load(&db, environment, month).unwrap();
            assert!(!next.sent);
            assert_ne!(
                next.payload(environment)["distinct_id"],
                payload["distinct_id"]
            );
        }
    }
}
