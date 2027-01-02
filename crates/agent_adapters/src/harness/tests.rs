use super::*;
use agentacle_agent_registry::AgentRule;
use chrono::Utc;
use std::fs;

fn adapter(home: &Path) -> JsonAgentAdapter {
    let mut adapter = JsonAgentAdapter::new(ID, home.join("backups"));
    adapter.registry = AgentRegistry::new(vec![AgentRule {
        id: ID.into(),
        name: "DeepSeek Harness".into(),
        paths: ["windows", "macos", "linux"]
            .into_iter()
            .map(|os| (os.into(), vec![home.to_string_lossy().into_owned()]))
            .collect(),
        config_files: vec!["profiles/web/cordis.patch.yml".into()],
    }]);
    adapter
}

fn provider() -> ProviderInstance {
    ProviderInstance {
        id: "ac-01".into(),
        agent_id: ID.into(),
        agent_ids: vec![ID.into()],
        name: "Team".into(),
        base_url: "https://example.invalid/v1".into(),
        protocol_type: ProtocolType::OpenaiCompatible,
        auth_type: "api-key".into(),
        auth_header: "Authorization".into(),
        key_ref: "instance:ac-01:api_key".into(),
        enabled: true,
        template_id: None,
        remark: None,
        // SQLite reserves this reference even with no custom headers.
        headers_ref: Some("instance:ac-01:headers".into()),
        responses_api: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    }
}

fn model(name: &str) -> Model {
    Model {
        id: "row".into(),
        provider_instance_id: provider().id,
        model_name: name.into(),
        display_name: format!("Label {name}"),
        enabled: true,
        capability_tags: vec![],
        context_window: None,
        support_tool: true,
        support_stream: true,
        support_vision: false,
    }
}

fn snapshot(home: &Path) -> PathBuf {
    fs::read_dir(home.join("backups").join(ID))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
        .join("config")
}

#[tokio::test]
async fn sync_preserves_foreign_settings_and_rotates_only_its_own_reference() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let web = home.join("profiles/web");
    fs::create_dir_all(&web).unwrap();
    let path = web.join(PATCH);
    let creds = home.join(CREDENTIALS);
    let original = "- id: other\n  config: {keep: true}\n- id: llm-pi-ai\n  config:\n    providers:\n      third: {apiKeyEnv: THIRD}\n";
    fs::write(&path, original).unwrap();
    let fixture = "version: 1\nrefs: {THIRD: fixture}\nrecords: {}\n";
    fs::write(&creds, fixture).unwrap();
    let a = adapter(home);
    a.apply_harness_models(&provider(), &[model("first")], "replacement-value")
        .await
        .unwrap();
    assert_eq!(
        fs::read_to_string(snapshot(home).join(PATCH)).unwrap(),
        original
    );
    assert!(fs::read_to_string(snapshot(home).join(CREDENTIALS)).unwrap() == fixture);
    let mut p = provider();
    p.responses_api = Some(ResponsesApiSupport::Native);
    a.apply_harness_models(&p, &[model("second")], "rotated-value")
        .await
        .unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(!text.contains("rotated-value"));
    let patch = parse(&text).unwrap();
    assert_eq!(patch[0]["config"]["keep"], true);
    let routes = &patch[1]["config"]["providers"];
    assert_eq!(routes["third"]["apiKeyEnv"], "THIRD");
    let route = &routes["agentacle-ac-01"];
    assert_eq!(route["models"].as_sequence().unwrap().len(), 1);
    assert_eq!(route["models"][0]["id"], "second");
    assert_eq!(route["api"], "openai-responses");
    assert_eq!(route["baseURL"], p.base_url);
    let doc = parse(&fs::read_to_string(&creds).unwrap()).unwrap();
    assert!(doc["refs"]["THIRD"] == "fixture");
    assert!(doc["refs"][route["apiKeyEnv"].as_str().unwrap()] == "rotated-value");
    let summary = a.read_config(path).await.unwrap();
    assert!(summary.raw.is_null());
    assert_eq!(summary.parsed, json!({"providerCount":2}));
    assert!(a.validate_config(&summary).await.unwrap().valid);
}

#[tokio::test]
async fn rejects_invalid_or_busy_files_without_exposing_secrets() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let web = home.join("profiles/web");
    let a = adapter(home);
    let apply = async || {
        a.apply_harness_models(&provider(), &[model("m")], "test-input")
            .await
    };
    assert!(matches!(apply().await, Err(AgentacleError::NotFound(_))));
    fs::create_dir_all(&web).unwrap();
    let path = web.join(PATCH);
    fs::write(&path, "[]").unwrap();
    let creds = home.join(CREDENTIALS);
    for bad in [
        "version: 2\nrefs: {}",
        "version: 1\nrefs: {BAD: [private-marker",
        "FLAT: private-marker",
    ] {
        fs::write(&creds, bad).unwrap();
        let err = apply().await.unwrap_err().to_string();
        assert!(!err.contains("private-marker") && !err.contains("test-input"));
        assert!(fs::read_to_string(&creds).unwrap() == bad);
        assert_eq!(fs::read_to_string(&path).unwrap(), "[]");
    }
    fs::write(&creds, "{}").unwrap();
    for bad in [
        "{}",
        "- id: llm-pi-ai\n  config: {providers: []}",
        "- id: llm-pi-ai\n  config: {providers: {third: {apiKeyEnv: AGENTACLE_AC_01_API_KEY}}}",
        "- id: llm-pi-ai\n  config: {providers: {agentacle-ac-01: {apiKeyEnv: THIRD}}}",
        "- id: llm-pi-ai\n  config: {}\n- id: llm-pi-ai\n  config: {}",
        "- id: unrelated\n  config: !!js something",
    ] {
        fs::write(&path, bad).unwrap();
        assert!(apply().await.is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), bad);
    }
    fs::write(&path, "[]").unwrap();
    fs::write(
        &creds,
        "version: 1\nrefs: {AGENTACLE_AC_01_API_KEY: existing}",
    )
    .unwrap();
    assert!(apply().await.is_err());
    fs::write(&creds, "{}").unwrap();
    let _lock = files::lock(&creds).unwrap();
    assert!(apply().await.is_err());
    assert!(!home.join("backups").exists());
}

#[tokio::test]
async fn backup_failure_leaves_both_files_untouched() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let web = home.join("profiles/web");
    fs::create_dir_all(&web).unwrap();
    fs::write(web.join(PATCH), "[]").unwrap();
    fs::write(home.join(CREDENTIALS), "{}").unwrap();
    fs::write(home.join("backups"), "blocked").unwrap();
    assert!(adapter(home)
        .apply_harness_models(&provider(), &[model("m")], "fixture")
        .await
        .is_err());
    assert_eq!(fs::read_to_string(web.join(PATCH)).unwrap(), "[]");
    assert_eq!(fs::read_to_string(home.join(CREDENTIALS)).unwrap(), "{}");
}

#[test]
fn conflicting_patch_rolls_back_credentials_and_keeps_backup() {
    for original in [Some("old"), None] {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let creds = home.join(CREDENTIALS);
        if let Some(text) = original {
            fs::write(&creds, text).unwrap();
        }
        let path = home.join(PATCH);
        fs::write(&path, "concurrent edit").unwrap();
        let result = files::commit(
            &adapter(home).config_manager,
            files::Change::new(&creds, original, "new"),
            files::Change::new(&path, Some("before"), "after"),
        );
        assert!(result.is_err());
        assert!(files::read(&creds).unwrap().as_deref() == original);
        assert_eq!(fs::read_to_string(&path).unwrap(), "concurrent edit");
        assert!(snapshot(home).join(CREDENTIALS).is_file());
    }
}

#[tokio::test]
async fn initializes_missing_files_and_rejects_duplicate_models() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let web = home.join("profiles/web");
    fs::create_dir_all(&web).unwrap();
    fs::write(web.join("cordis.yml"), "[]").unwrap();
    let a = adapter(home);
    let mut p = provider();
    p.protocol_type = ProtocolType::Anthropic;
    p.auth_header = "x-api-key".into();
    assert!(a
        .apply_harness_models(&p, &[model("a"), model("a")], "fixture")
        .await
        .is_err());
    assert!(!web.join(PATCH).exists());
    a.apply_harness_models(&p, &[model("a")], "fixture")
        .await
        .unwrap();
    assert!(fs::read_to_string(web.join(PATCH))
        .unwrap()
        .contains("anthropic-messages"));
    assert!(home.join(CREDENTIALS).is_file());
    assert_eq!(
        fs::read_to_string(snapshot(home).join(PATCH)).unwrap(),
        "[]\n"
    );
}

#[tokio::test]
#[ignore = "requires DeepSeek Harness on PATH"]
async fn installed_harness_loads_generated_profile() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let dump = || {
        #[cfg(windows)]
        let mut cmd = {
            let mut c = std::process::Command::new("cmd");
            c.args(["/D", "/C", "dsh"]);
            c
        };
        #[cfg(not(windows))]
        let mut cmd = std::process::Command::new("dsh");
        cmd.current_dir(home)
            .env("DSH_HOME", home)
            .args(["web", "--dump-config"])
            .output()
            .unwrap()
    };
    assert!(dump().status.success());
    adapter(home)
        .apply_harness_models(&provider(), &[model("test-harness-model")], "test-input")
        .await
        .unwrap();
    let output = dump();
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("test-harness-model") && text.contains("AGENTACLE_AC_01_API_KEY"));
    assert!(!text.contains("test-input"));
}
