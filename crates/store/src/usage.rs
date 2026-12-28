use super::*;
use agentacle_core::UsageCost;
use serde_json::{json, Value};
use std::collections::BTreeMap;

// Old gateways may have included hits in input or substituted local estimates.
// Never rewrite raw logs or silently count unclassified history as measured.
pub(super) fn install_view(db: &Connection) -> Result<()> {
    db.execute_batch("
        CREATE TEMP VIEW IF NOT EXISTS measured_requests AS
        WITH classified AS (
          SELECT *, CASE
            WHEN usage_source IS NULL THEN 'legacy'
            WHEN usage_source='reported' AND input_tokens>=0 AND output_tokens>=0
              AND COALESCE(cache_read_input_tokens,0)>=0 AND COALESCE(cache_creation_input_tokens,0)>=0 THEN 'reported'
            WHEN usage_source='estimated' THEN 'estimated'
            ELSE 'missing' END AS source
          FROM request_logs
        )
        SELECT id, NULLIF(trim(project_id),'') AS project_id, project_name, project_path,
          session_id, conversation_id, conversation_name, turn_id, turn_index, turn_name,
          activity_id, activity_type, activity_name, correlation_id, agent_id, agent_name,
          runtime_id, runtime_name, provider_instance_id, provider_name, model_id, model_name,
          trace_json, request_path, status_code, duration_ms, error_message, created_at, source AS usage_source,
          CASE WHEN source='reported' THEN input_tokens END AS input_tokens,
          CASE WHEN source='reported' THEN output_tokens END AS output_tokens,
          CASE WHEN source='estimated' THEN COALESCE(input_tokens,
            COALESCE(message_input_tokens,0)+COALESCE(tool_definition_input_tokens,0)+
            COALESCE(tool_result_input_tokens,0)+COALESCE(other_input_tokens,0)) END AS estimated_input_tokens,
          CASE WHEN source='estimated' THEN output_tokens END AS estimated_output_tokens,
          CASE WHEN source='reported' THEN cache_creation_input_tokens END AS cache_creation_input_tokens,
          CASE WHEN source='reported' THEN cache_read_input_tokens END AS cache_read_input_tokens,
          CASE WHEN source='reported' THEN cache_creation_count END AS cache_creation_count,
          CASE WHEN source='reported' THEN cache_hit_count END AS cache_hit_count,
          cache_source, local_cache_eligible_tokens, local_cache_reused_tokens, local_cache_new_tokens,
          local_cache_hit_count, local_cache_source, message_input_tokens, tool_definition_input_tokens,
          tool_result_input_tokens, other_input_tokens, input_breakdown_source
        FROM classified;
        CREATE TEMP VIEW IF NOT EXISTS priced_requests AS
        SELECT r.*, p.currency,
          (r.input_tokens*p.input_per_million + r.output_tokens*p.output_per_million +
           COALESCE(r.cache_read_input_tokens,0)*p.cache_read_per_million +
           COALESCE(r.cache_creation_input_tokens,0)*p.cache_write_per_million)/1000000.0 AS amount
        FROM measured_requests r LEFT JOIN usage_prices p ON p.rowid = CASE WHEN r.usage_source='reported'
        THEN COALESCE(
          (SELECT rowid FROM usage_prices WHERE provider_instance_id=COALESCE(NULLIF(r.provider_instance_id,''),'')
           AND model_name=r.model_name AND julianday(effective_from)<=julianday(r.created_at)
           ORDER BY julianday(effective_from) DESC LIMIT 1),
          (SELECT rowid FROM usage_prices WHERE provider_instance_id=COALESCE(NULLIF(r.provider_instance_id,''),'')
           AND model_name='' AND julianday(effective_from)<=julianday(r.created_at)
           ORDER BY julianday(effective_from) DESC LIMIT 1),
          (SELECT rowid FROM usage_prices WHERE provider_instance_id='' AND model_name=''
           AND julianday(effective_from)<=julianday(r.created_at)
           ORDER BY julianday(effective_from) DESC LIMIT 1)
        ) END;").map_err(storage_err)
}

pub(super) fn add_cost(
    cost: &mut UsageCost,
    source: &str,
    currency: Option<&str>,
    amount: Option<f64>,
    count: i64,
) {
    match (source, currency, amount) {
        ("reported", Some(code), Some(value)) => {
            if !value.is_finite() || value < 0.0 {
                cost.unpriced += count;
                return;
            }
            *cost.amounts.entry(code.into()).or_default() += value;
            cost.priced += count;
        }
        ("reported", _, _) => cost.unpriced += count,
        ("estimated", _, _) => cost.estimated += count,
        ("legacy", _, _) => cost.legacy += count,
        _ => cost.missing += count,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use agentacle_secret_store::MemorySecretStore;

    fn rate(provider: &str, model: Option<&str>, code: &str, input: f64, date: &str) -> UsagePrice {
        UsagePrice {
            provider_instance_id: provider.into(),
            model_name: model.map(str::to_owned),
            currency: code.into(),
            input_per_million: input,
            output_per_million: 4.,
            cache_read_per_million: 0.5,
            cache_write_per_million: 3.,
            effective_from: format!("{date}T00:00:00Z"),
        }
    }

    #[test]
    fn prices_persist_match_once_and_reconcile_by_currency() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("usage.sqlite");
        let store = SqliteStore::open(&path, MemorySecretStore::default()).unwrap();
        for price in [
            rate("", None, "EUR", 10., "2025-01-01"),
            rate("one", None, "USD", 2., "2025-01-02"),
            rate("one", Some("m"), "CNY", 5., "2025-01-03"),
            rate("one", Some("m"), "CNY", 6., "2025-01-04"),
            rate("one", None, "USD", 9., "2025-01-05"),
        ] {
            store.set_usage_price(&price).unwrap();
        }
        assert!(store
            .set_usage_price(&rate("", None, "USD", -1., "2025-01-01"))
            .is_err());
        drop(store);
        let store = SqliteStore::open(&path, MemorySecretStore::default()).unwrap();
        for (date, provider, model) in [
            ("01", "two", "m"),
            ("02", "one", "m"),
            ("03", "one", "m"),
            ("05", "one", "m"),
            ("05", "one", "other"),
        ] {
            let id = store
                .record_request_log(&NewRequestLog {
                    usage_source: Some("reported".into()),
                    provider_instance_id: Some(provider.into()),
                    model_name: Some(model.into()),
                    project_id: Some("repo".into()),
                    conversation_id: Some("thread".into()),
                    input_tokens: Some(1_000_000),
                    output_tokens: Some(250_000),
                    cache_read_input_tokens: Some(2_000_000),
                    cache_creation_input_tokens: Some(100_000),
                    ..Default::default()
                })
                .unwrap();
            store
                .connection
                .lock()
                .unwrap()
                .execute(
                    "UPDATE request_logs SET created_at=? WHERE id=?",
                    params![format!("2025-01-{date}T00:00:00+00:00"), id],
                )
                .unwrap();
        }
        let book = store.list_usage_prices().unwrap();
        assert_eq!(book["prices"].as_array().unwrap().len(), 5);
        let rows = store.project_usage(None, None).unwrap();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row["requests"], 5);
        assert_eq!(row["parts"].as_array().unwrap().len(), 3);
        let activities = store
            .list_activity_usage(20, 0, None, None, None, None)
            .unwrap();
        assert_eq!(activities.len(), 1);
        let group = &activities[0];
        assert_eq!(group.model_name, None);
        assert_eq!(group.cost.priced, 5);
        assert_eq!(group.total_tokens, 16_750_000);
        assert_eq!(
            group.total_tokens,
            group.children.iter().map(|c| c.total_tokens).sum::<i64>()
        );
        for (code, expected) in [("EUR", 12.3), ("USD", 15.6), ("CNY", 15.6)] {
            assert!((group.cost.amounts[code] - expected).abs() < 1e-9);
            assert!((row["cost"]["amounts"][code].as_f64().unwrap() - expected).abs() < 1e-9);
            let parts: f64 = row["parts"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|part| part["cost"]["amounts"][code].as_f64())
                .sum();
            assert!((parts - expected).abs() < 1e-9);
        }
    }

    #[test]
    fn estimates_missing_legacy_and_zero_rates_stay_distinct() {
        let store = SqliteStore::in_memory(MemorySecretStore::default()).unwrap();
        let mut price = rate("free", None, "USD", 0., "2020-01-01");
        price.output_per_million = 0.;
        store.set_usage_price(&price).unwrap();
        for (provider, source) in [
            ("free", "reported"),
            ("paid", "reported"),
            ("free", "missing"),
            ("free", "estimated"),
            ("free", "legacy"),
        ] {
            let id = store
                .record_request_log(&NewRequestLog {
                    usage_source: Some(source.into()),
                    provider_instance_id: Some(provider.into()),
                    project_id: Some("".into()),
                    input_tokens: Some(100),
                    output_tokens: Some(10),
                    input_breakdown_source: Some("request-structure:v1".into()),
                    ..Default::default()
                })
                .unwrap();
            if source == "legacy" {
                store
                    .connection
                    .lock()
                    .unwrap()
                    .execute("UPDATE request_logs SET usage_source=NULL WHERE id=?", [id])
                    .unwrap();
            }
        }
        let rows = store.project_usage(None, None).unwrap();
        assert_eq!(rows[0]["input"], 200);
        assert_eq!(rows[0]["id"], Value::Null);
        let cost = &rows[0]["cost"];
        assert_eq!(cost["amounts"]["USD"], 0.);
        for k in ["estimated", "missing", "legacy", "priced", "unpriced"] {
            assert_eq!(cost[k], 1);
        }
        assert_eq!(
            store.count_activity_usage(None, None, None, None).unwrap(),
            5
        );
        assert_eq!(
            store
                .list_activity_usage(20, 0, None, None, None, None)
                .unwrap()
                .len(),
            5
        );
    }

    #[test]
    fn unattributed_provider_names_remain_separate_in_project_breakdown() {
        let store = SqliteStore::in_memory(MemorySecretStore::default()).unwrap();
        for provider in ["First", "Second"] {
            store
                .record_request_log(&NewRequestLog {
                    usage_source: Some("reported".into()),
                    project_id: Some("repo".into()),
                    provider_name: Some(provider.into()),
                    model_name: Some("shared-model".into()),
                    input_tokens: Some(10),
                    output_tokens: Some(2),
                    ..Default::default()
                })
                .unwrap();
        }
        let projects = store.project_usage(None, None).unwrap();
        let parts = projects[0]["parts"].as_array().unwrap();
        assert_eq!(parts.len(), 2);
        let names: std::collections::BTreeSet<_> = parts
            .iter()
            .map(|part| part["provider"].as_str().unwrap())
            .collect();
        assert_eq!(names, std::collections::BTreeSet::from(["First", "Second"]));
    }

    #[test]
    fn stream_update_replaces_estimate_and_reconciles_trace_and_price() {
        let store = SqliteStore::in_memory(MemorySecretStore::default()).unwrap();
        store
            .set_usage_price(&rate("", None, "USD", 1., "2025-01-01"))
            .unwrap();
        let id = store
            .record_request_log(&NewRequestLog {
                usage_source: Some("estimated".into()),
                message_input_tokens: Some(190),
                ..Default::default()
            })
            .unwrap();
        store
            .update_request_log_tokens(
                &id,
                &TokenUsage {
                    usage_source: Some("reported".into()),
                    input_tokens: Some(100),
                    output_tokens: Some(0),
                    trace: Some(agentacle_core::RequestTrace {
                        identity: "conversation".into(),
                        fallback_status: Some(429),
                        first_chunk_ms: Some(12),
                        completed_ms: Some(79),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            )
            .unwrap();
        let log = store
            .list_request_logs(1, 0, None, None, None, None)
            .unwrap()
            .remove(0);
        let trace = log.trace.unwrap();
        assert_eq!(trace.completed_ms, Some(79));
        assert_eq!(trace.fallback_status, Some(429));
        assert_eq!(log.estimated_input_tokens, None);
        assert_eq!(log.cost.priced, 1);
        assert_eq!(log.cost.amounts["USD"], 0.0001);
    }

    #[test]
    fn estimated_request_tokens_are_visible_but_excluded_from_reported_totals() {
        let store = SqliteStore::in_memory(MemorySecretStore::default()).unwrap();
        let id = store
            .record_request_log(&NewRequestLog {
                usage_source: Some("estimated".into()),
                message_input_tokens: Some(240),
                tool_definition_input_tokens: Some(50),
                tool_result_input_tokens: Some(30),
                other_input_tokens: Some(10),
                input_breakdown_source: Some("request-structure:v1".into()),
                ..Default::default()
            })
            .unwrap();
        let log = store
            .list_request_logs(10, 0, None, None, None, None)
            .unwrap()
            .into_iter()
            .find(|log| log.id == id)
            .unwrap();
        assert_eq!(log.usage_source.as_deref(), Some("estimated"));
        assert_eq!(log.input_tokens, None);
        assert_eq!(log.estimated_input_tokens, Some(330));
        assert_eq!(
            store.project_usage(None, None).unwrap()[0]["estimatedInput"],
            330
        );
        let activity = store
            .list_activity_usage(10, 0, None, None, None, None)
            .unwrap();
        assert_eq!(activity[0].children[0].estimated_tokens, 330);
    }

    #[test]
    fn all_unclassified_history_stays_unknown_and_unpriced() {
        let store = SqliteStore::in_memory(MemorySecretStore::default()).unwrap();
        store
            .set_usage_price(&rate("p", None, "USD", 1.0, "2020-01-01"))
            .unwrap();
        let unclassified = store
            .record_request_log(&NewRequestLog {
                provider_instance_id: Some("p".into()),
                model_name: Some("m".into()),
                cache_source: Some("provider".into()),
                status_code: Some(200),
                input_tokens: Some(100),
                output_tokens: Some(20),
                input_breakdown_source: Some("request-structure:v1".into()),
                ..Default::default()
            })
            .unwrap();
        let legacy = store
            .record_request_log(&NewRequestLog {
                provider_instance_id: Some("p".into()),
                model_name: Some("m".into()),
                input_tokens: Some(100),
                output_tokens: Some(20),
                cache_read_input_tokens: Some(80),
                ..Default::default()
            })
            .unwrap();
        let db = store.connection.lock().unwrap();
        db.execute(
            "UPDATE request_logs SET usage_source=NULL WHERE id IN (?1,?2)",
            params![unclassified, legacy],
        )
        .unwrap();
        drop(db);
        let rows = store.project_usage(None, None).unwrap();
        assert_eq!(
            rows.iter()
                .map(|r| r["input"].as_i64().unwrap())
                .sum::<i64>(),
            0
        );
        assert_eq!(
            rows.iter()
                .map(|r| r["output"].as_i64().unwrap())
                .sum::<i64>(),
            0
        );
        assert_eq!(
            rows.iter()
                .map(|r| r["cost"]["priced"].as_i64().unwrap())
                .sum::<i64>(),
            0
        );
        assert_eq!(
            rows.iter()
                .map(|r| r["cost"]["legacy"].as_i64().unwrap())
                .sum::<i64>(),
            2
        );
    }

    #[test]
    fn same_window_is_isolated_by_project_and_midnight_is_inclusive() {
        let store = SqliteStore::in_memory(MemorySecretStore::default()).unwrap();
        for (project, stamp) in [
            ("a", "2025-02-03T00:00:00.150000+00:00"),
            ("b", "2025-02-03T23:59:59.999999+00:00"),
            ("a", "2025-02-04T00:00:00+00:00"),
        ] {
            let id = store
                .record_request_log(&NewRequestLog {
                    project_id: Some(project.into()),
                    conversation_id: Some("shared".into()),
                    ..Default::default()
                })
                .unwrap();
            store
                .connection
                .lock()
                .unwrap()
                .execute(
                    "UPDATE request_logs SET created_at=? WHERE id=?",
                    params![stamp, id],
                )
                .unwrap();
        }
        let day = Some("2025-02-03");
        let scope = RequestScope {
            project_id: Some("a".into()),
            ..Default::default()
        };
        assert_eq!(store.count_activity_usage(day, day, None, None).unwrap(), 2);
        assert_eq!(
            store
                .count_scoped_usage(day, day, None, None, &scope)
                .unwrap(),
            1
        );
        let rows = store
            .list_scoped_usage(20, 0, day, day, None, None, &scope)
            .unwrap();
        assert_eq!(rows[0].request_count, 1);
        assert_eq!(
            store
                .project_usage(
                    Some("2025-02-03T00:00:00.000Z"),
                    Some("2025-02-04T00:00:00.000Z")
                )
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn reused_conversation_id_is_isolated_by_session() {
        let store = SqliteStore::in_memory(MemorySecretStore::default()).unwrap();
        for session in ["first", "second"] {
            store
                .record_request_log(&NewRequestLog {
                    session_id: Some(session.into()),
                    conversation_id: Some("reused-id".into()),
                    ..Default::default()
                })
                .unwrap();
        }
        assert_eq!(
            store.count_activity_usage(None, None, None, None).unwrap(),
            2
        );
        assert_eq!(
            store
                .list_activity_usage(10, 0, None, None, None, None)
                .unwrap()
                .len(),
            2
        );
    }
}

#[derive(Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Totals {
    requests: i64,
    success: i64,
    input: i64,
    output: i64,
    estimated_input: i64,
    estimated_output: i64,
    cached: i64,
    written: i64,
    duration: i64,
    timed: i64,
    cost: UsageCost,
}
impl Totals {
    fn include(&mut self, row: &rusqlite::Row<'_>) -> rusqlite::Result<()> {
        let count: i64 = row.get("requests")?;
        self.requests += count;
        self.success += row.get::<_, i64>("success")?;
        self.input += row.get::<_, i64>("normal")?;
        self.output += row.get::<_, i64>("generated")?;
        self.estimated_input += row.get::<_, i64>("estimated_input")?;
        self.estimated_output += row.get::<_, i64>("estimated_output")?;
        self.cached += row.get::<_, i64>("cached")?;
        self.written += row.get::<_, i64>("written")?;
        self.duration += row.get::<_, i64>("duration")?;
        self.timed += row.get::<_, i64>("timed")?;
        add_cost(
            &mut self.cost,
            &row.get::<_, String>("usage_source")?,
            row.get::<_, Option<String>>("currency")?.as_deref(),
            row.get("amount")?,
            count,
        );
        Ok(())
    }
}
#[derive(Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Breakdown {
    provider_instance_id: Option<String>,
    provider: Option<String>,
    model: Option<String>,
    #[serde(flatten)]
    totals: Totals,
}
#[derive(Default)]
struct Project {
    name: Option<String>,
    totals: Totals,
    parts: BTreeMap<(Option<String>, Option<String>, Option<String>), Breakdown>,
}

impl<S: SecretStore + Clone + 'static> SqliteStore<S> {
    pub fn list_usage_prices(&self) -> Result<Value> {
        let db = self.connection.lock().map_err(lock_err)?;
        let mut stmt = db
            .prepare(
                "SELECT provider_instance_id, NULLIF(model_name,''), currency,
            input_per_million, cache_read_per_million, cache_write_per_million,
            output_per_million, effective_from FROM usage_prices ORDER BY effective_from DESC",
            )
            .map_err(storage_err)?;
        let prices = stmt
            .query_map([], |r| {
                Ok(UsagePrice {
                    provider_instance_id: r.get(0)?,
                    model_name: r.get(1)?,
                    currency: r.get(2)?,
                    input_per_million: r.get(3)?,
                    cache_read_per_million: r.get(4)?,
                    cache_write_per_million: r.get(5)?,
                    output_per_million: r.get(6)?,
                    effective_from: r.get(7)?,
                })
            })
            .map_err(storage_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage_err)?;
        let mut stmt = db
            .prepare(
                "SELECT p.id,p.name,m.model_name FROM provider_instances p
            LEFT JOIN models m ON m.provider_instance_id=p.id
            UNION SELECT provider_instance_id, provider_name, model_name FROM request_logs
            WHERE NULLIF(provider_instance_id,'') IS NOT NULL ORDER BY 2,3",
            )
            .map_err(storage_err)?;
        let options = stmt
            .query_map([], |r| {
                Ok(json!({"id":r.get::<_, String>(0)?,
            "name":r.get::<_,Option<String>>(1)?, "model":r.get::<_,Option<String>>(2)?}))
            })
            .map_err(storage_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage_err)?;
        Ok(json!({"prices":prices,"options":options}))
    }

    pub fn set_usage_price(&self, price: &UsagePrice) -> Result<()> {
        let model = price.model_name.as_deref().unwrap_or("").trim();
        let provider = price.provider_instance_id.trim();
        if (provider.is_empty() && (!model.is_empty() || !price.provider_instance_id.is_empty()))
            || price.currency.len() != 3
            || !price.currency.bytes().all(|b| b.is_ascii_uppercase())
            || [
                price.input_per_million,
                price.cache_read_per_million,
                price.cache_write_per_million,
                price.output_per_million,
            ]
            .iter()
            .any(|v| !v.is_finite() || *v < 0.0 || *v > 1e12)
        {
            return Err(storage_err("Invalid usage price"));
        }
        let effective = DateTime::parse_from_rfc3339(&price.effective_from)
            .map_err(storage_err)?
            .with_timezone(&Utc)
            .to_rfc3339();
        let db = self.connection.lock().map_err(lock_err)?;
        // Append only. Earlier rates remain available when a price changes.
        db.execute("INSERT INTO usage_prices(provider_instance_id,model_name,currency,
            input_per_million,cache_read_per_million,cache_write_per_million,output_per_million,effective_from)
            VALUES (?1,?2,?3,?4,?5,?6,?7,?8)", params![provider,model,price.currency,
            price.input_per_million,price.cache_read_per_million,price.cache_write_per_million,
            price.output_per_million,effective]).map_err(storage_err)?;
        Ok(())
    }

    pub fn project_usage(&self, since: Option<&str>, until: Option<&str>) -> Result<Vec<Value>> {
        let db = self.connection.lock().map_err(lock_err)?;
        let boundary = |s: &str| {
            DateTime::parse_from_rfc3339(s)
                .map(|dt| dt.with_timezone(&Utc).to_rfc3339())
                .map_err(storage_err)
        };
        let since = since.map(boundary).transpose()?;
        let until = until.map(boundary).transpose()?;
        let mut stmt = db.prepare("SELECT project_id,project_name,provider_instance_id,provider_name,model_name,
            usage_source,currency,SUM(amount) AS amount,COUNT(*) AS requests,
            SUM(CASE WHEN status_code BETWEEN 200 AND 399 THEN 1 ELSE 0 END) AS success,
            SUM(IFNULL(input_tokens,0)) AS normal, SUM(IFNULL(output_tokens,0)) AS generated,
            SUM(IFNULL(estimated_input_tokens,0)) AS estimated_input,
            SUM(IFNULL(estimated_output_tokens,0)) AS estimated_output,
            SUM(IFNULL(cache_read_input_tokens,0)) AS cached, SUM(IFNULL(cache_creation_input_tokens,0)) AS written,
            SUM(IFNULL(duration_ms,0)) AS duration, COUNT(duration_ms) AS timed, MAX(created_at) AS last_seen
            FROM priced_requests WHERE (?1 IS NULL OR created_at>=?1) AND (?2 IS NULL OR created_at<?2)
            GROUP BY project_id,project_name,provider_instance_id,provider_name,model_name,usage_source,currency
            ORDER BY last_seen DESC").map_err(storage_err)?;
        let mut projects = BTreeMap::<Option<String>, Project>::new();
        let mut rows = stmt.query(params![since, until]).map_err(storage_err)?;
        while let Some(r) = rows.next().map_err(storage_err)? {
            let project = projects.entry(r.get(0).map_err(storage_err)?).or_default();
            if project.name.is_none() {
                project.name = r.get(1).map_err(storage_err)?;
            }
            project.totals.include(r).map_err(storage_err)?;
            let id = r.get::<_, Option<String>>(2).map_err(storage_err)?;
            let provider = r.get::<_, Option<String>>(3).map_err(storage_err)?;
            let model = r.get::<_, Option<String>>(4).map_err(storage_err)?;
            let part = project
                .parts
                .entry((id.clone(), provider.clone(), model.clone()))
                .or_default();
            part.provider_instance_id = id;
            part.provider = provider;
            part.model = model;
            part.totals.include(r).map_err(storage_err)?;
        }
        let mut result = Vec::new();
        for (id, project) in projects {
            let mut row = json!(project.totals);
            row["id"] = json!(id);
            row["name"] = json!(project.name);
            row["latency"] = json!(project.totals.duration.checked_div(project.totals.timed));
            row["parts"] = json!(project.parts.into_values().collect::<Vec<_>>());
            result.push(row);
        }
        result.sort_by_key(|r| std::cmp::Reverse(r["requests"].as_i64()));
        Ok(result)
    }

    fn window_filter(
        start: Option<&str>,
        end: Option<&str>,
        status: Option<&str>,
        offset: Option<i32>,
        scope: &RequestScope,
    ) -> (String, Vec<String>) {
        let (from, until) = Self::date_range_to_utc(start, end, offset);
        let mut clauses = vec!["1"];
        let mut values = Vec::new();
        if let Some(t) = from {
            clauses.push("created_at>=?");
            values.push(t);
        }
        if let Some(t) = until {
            clauses.push("created_at<?");
            values.push(t);
        }
        match status {
            Some("success") => clauses.push("status_code BETWEEN 200 AND 399"),
            Some("error") => clauses.push("IFNULL(status_code,0) NOT BETWEEN 200 AND 399"),
            _ => (),
        }
        for (k, v) in scope.filters() {
            clauses.push(k);
            values.push(v.clone());
        }
        let conditions = clauses.join(" AND ");
        (format!("SELECT id,created_at, json_array(project_id,agent_id,session_id,
            CASE WHEN NULLIF(conversation_id,'') IS NOT NULL THEN 'conversation'
              WHEN NULLIF(session_id,'') IS NOT NULL THEN 'session'
              WHEN NULLIF(activity_id,'') IS NOT NULL THEN 'activity' ELSE 'request' END,
            COALESCE(NULLIF(conversation_id,''),NULLIF(session_id,''),NULLIF(activity_id,''),id)) AS window_key
            FROM measured_requests WHERE {conditions}"),values)
    }

    pub fn count_activity_usage(
        &self,
        start: Option<&str>,
        end: Option<&str>,
        status: Option<&str>,
        tz: Option<i32>,
    ) -> Result<i64> {
        self.count_scoped_usage(start, end, status, tz, &RequestScope::default())
    }

    pub fn count_scoped_usage(
        &self,
        start: Option<&str>,
        end: Option<&str>,
        status: Option<&str>,
        tz: Option<i32>,
        scope: &RequestScope,
    ) -> Result<i64> {
        let db = self.connection.lock().map_err(lock_err)?;
        let (filter, params) = Self::window_filter(start, end, status, tz, scope);
        db.query_row(
            &format!("SELECT COUNT(DISTINCT window_key) FROM ({filter})"),
            rusqlite::params_from_iter(params),
            |r| r.get(0),
        )
        .map_err(storage_err)
    }

    pub fn list_activity_usage(
        &self,
        limit: i64,
        offset: i64,
        start: Option<&str>,
        end: Option<&str>,
        status: Option<&str>,
        tz: Option<i32>,
    ) -> Result<Vec<ActivityUsageRow>> {
        self.list_scoped_usage(
            limit,
            offset,
            start,
            end,
            status,
            tz,
            &RequestScope::default(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn list_scoped_usage(
        &self,
        limit: i64,
        offset: i64,
        start: Option<&str>,
        end: Option<&str>,
        status: Option<&str>,
        tz: Option<i32>,
        scope: &RequestScope,
    ) -> Result<Vec<ActivityUsageRow>> {
        let db = self.connection.lock().map_err(lock_err)?;
        let (filter, mut params) = Self::window_filter(start, end, status, tz, scope);
        params.push(limit.to_string());
        params.push(offset.to_string());
        // One snapshot for the page and its children. Break equal timestamps deterministically.
        let mut stmt = db
            .prepare(&format!(
                "WITH filtered AS MATERIALIZED ({filter}), page AS (
            SELECT window_key,MAX(created_at) AS last FROM filtered GROUP BY window_key
            ORDER BY last DESC,window_key LIMIT ? OFFSET ?)
            SELECT r.*, f.window_key FROM page p JOIN filtered f USING(window_key)
            JOIN priced_requests r ON r.id=f.id
            ORDER BY p.last DESC,f.window_key,r.created_at DESC,r.id DESC"
            ))
            .map_err(storage_err)?;
        let mut rows = stmt
            .query(rusqlite::params_from_iter(params))
            .map_err(storage_err)?;
        let mut result = Vec::new();
        let mut current = String::new();
        let mut children = Vec::new();
        let mut title = None;
        while let Some(r) = rows.next().map_err(storage_err)? {
            let key: String = r.get("window_key").map_err(storage_err)?;
            if key != current && !children.is_empty() {
                result.push(window(
                    &current,
                    title.take(),
                    std::mem::take(&mut children),
                ));
            }
            current = key;
            let name: Option<String> = r.get("conversation_name").map_err(storage_err)?;
            if let Some(n) = name
                .as_deref()
                .map(str::trim)
                .filter(|n| !matches!(*n, "" | "Agent conversation" | "Claude Code conversation"))
            {
                title = Some(n.trim_start_matches("Agent conversation - ").to_owned());
            }
            children.push(child(r).map_err(storage_err)?);
        }
        if !children.is_empty() {
            result.push(window(&current, title, children));
        }
        Ok(result)
    }
}

fn child(r: &rusqlite::Row<'_>) -> rusqlite::Result<ActivityUsageChildRow> {
    let number = |k: &str| r.get::<_, Option<i64>>(k).map(Option::unwrap_or_default);
    let text = |k: &str| {
        r.get::<_, Option<String>>(k)
            .map(|v| v.filter(|s| !s.trim().is_empty()))
    };
    let id: String = r.get("id")?;
    let usage_source: String = r.get("usage_source")?;
    let mut cost = UsageCost::default();
    add_cost(
        &mut cost,
        &usage_source,
        text("currency")?.as_deref(),
        r.get("amount")?,
        1,
    );
    let time = parse_time(r.get("created_at")?);
    let input_tokens = number("input_tokens")?;
    let output_tokens = number("output_tokens")?;
    let cache_creation_tokens = number("cache_creation_input_tokens")?;
    let cache_read_tokens = number("cache_read_input_tokens")?;
    Ok(ActivityUsageChildRow {
        usage_source,
        cost,
        provider_instance_id: text("provider_instance_id")?,
        session_id: text("session_id")?,
        conversation_id: text("conversation_id")?,
        turn_id: text("turn_id")?.unwrap_or_else(|| format!("request:{id}")),
        turn_index: r.get::<_, Option<i64>>("turn_index")?.unwrap_or(1),
        turn_name: text("turn_name")?.unwrap_or_else(|| "User request".into()),
        activity_id: id,
        activity_type: text("activity_type")?.unwrap_or_else(|| "request".into()),
        activity_name: text("activity_name")?
            .or(text("conversation_name")?)
            .or(text("request_path")?)
            .unwrap_or_else(|| "Request".into()),
        agent_name: text("agent_name")?,
        runtime_name: text("runtime_name")?,
        provider_name: text("provider_name")?,
        model_name: text("model_name")?,
        request_count: 1,
        success_count: i64::from((200..400).contains(&number("status_code")?)),
        input_tokens,
        output_tokens,
        estimated_tokens: number("estimated_input_tokens")? + number("estimated_output_tokens")?,
        cache_creation_tokens,
        cache_read_tokens,
        local_cache_reused_tokens: number("local_cache_reused_tokens")?,
        local_cache_new_tokens: number("local_cache_new_tokens")?,
        message_input_tokens: number("message_input_tokens")?,
        tool_definition_input_tokens: number("tool_definition_input_tokens")?,
        tool_result_input_tokens: number("tool_result_input_tokens")?,
        total_tokens: input_tokens + output_tokens + cache_creation_tokens + cache_read_tokens,
        avg_latency_ms: r.get("duration_ms")?,
        first_seen_at: time,
        last_seen_at: time,
    })
}

fn window(
    key: &str,
    title: Option<String>,
    children: Vec<ActivityUsageChildRow>,
) -> ActivityUsageRow {
    let first = &children[0];
    let id = first
        .conversation_id
        .clone()
        .or(first.session_id.clone())
        .unwrap_or_else(|| key.into());
    let name = title.unwrap_or_else(|| "Agent conversation".into());
    let mut cost = UsageCost::default();
    let mut elapsed = 0.;
    let mut timed = 0;
    for c in &children {
        if let Some(ms) = c.avg_latency_ms {
            elapsed += ms;
            timed += 1;
        }
        let amount = c.cost.amounts.first_key_value();
        add_cost(
            &mut cost,
            &c.usage_source,
            amount.map(|(k, _)| k.as_str()),
            amount.map(|(_, v)| *v),
            1,
        );
    }
    let common = |field: fn(&ActivityUsageChildRow) -> &Option<String>| {
        field(first)
            .clone()
            .filter(|_| children.iter().all(|c| field(c) == field(first)))
    };
    ActivityUsageRow {
        cost,
        session_id: common(|c| &c.session_id),
        conversation_id: id.clone(),
        conversation_name: name.clone(),
        activity_id: if key.starts_with("[null,null,") {
            id
        } else {
            key.into()
        },
        activity_type: "conversation".into(),
        activity_name: name,
        agent_name: common(|c| &c.agent_name),
        runtime_name: common(|c| &c.runtime_name),
        provider_name: common(|c| &c.provider_name),
        model_name: common(|c| &c.model_name),
        request_count: children.len() as i64,
        success_count: children.iter().map(|c| c.success_count).sum(),
        input_tokens: children.iter().map(|c| c.input_tokens).sum(),
        output_tokens: children.iter().map(|c| c.output_tokens).sum(),
        estimated_tokens: children.iter().map(|c| c.estimated_tokens).sum(),
        cache_creation_tokens: children.iter().map(|c| c.cache_creation_tokens).sum(),
        cache_read_tokens: children.iter().map(|c| c.cache_read_tokens).sum(),
        local_cache_reused_tokens: children.iter().map(|c| c.local_cache_reused_tokens).sum(),
        local_cache_new_tokens: children.iter().map(|c| c.local_cache_new_tokens).sum(),
        message_input_tokens: children.iter().map(|c| c.message_input_tokens).sum(),
        tool_definition_input_tokens: children
            .iter()
            .map(|c| c.tool_definition_input_tokens)
            .sum(),
        tool_result_input_tokens: children.iter().map(|c| c.tool_result_input_tokens).sum(),
        total_tokens: children.iter().map(|c| c.total_tokens).sum(),
        avg_latency_ms: (timed > 0).then(|| elapsed / timed as f64),
        first_seen_at: children.last().unwrap().first_seen_at,
        last_seen_at: first.last_seen_at,
        children,
    }
}
