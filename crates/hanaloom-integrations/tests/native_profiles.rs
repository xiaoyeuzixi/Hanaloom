use hanaloom_core::{ApiProtocol, CredentialRef, Provider};
use hanaloom_integrations::{native, providers};
use std::path::Path;

fn file(root: &Path, name: &str, contents: &str) {
    let path = root.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, contents).unwrap();
}

#[test]
fn imports_api_configuration_without_executing_helpers_or_oauth() {
    let temp = tempfile::tempdir().unwrap();
    file(
        temp.path(),
        ".codex/config.toml",
        r#"
model = "fixture-model"
model_provider = "direct"
[model_providers.direct]
base_url = "https://fixture.invalid/v1"
env_key = "FIXTURE_KEY"
wire_api = "responses"
[model_providers.helper]
base_url = "https://fixture.invalid/v1"
experimental_bearer_token = "synthetic-token"
auth = {command = "THIS_MUST_NEVER_EXECUTE"}
"#,
    );
    file(
        temp.path(),
        ".config/opencode/opencode.jsonc",
        "// empty config fallback",
    );
    file(
        temp.path(),
        ".config/opencode/opencode.json",
        r#"{"provider":{"oauth":{"options":{"baseURL":"https://fixture.invalid/v1"}},"api":{"npm":"@ai-sdk/openai-compatible","options":{"baseURL":"https://fixture.invalid/v1","apiKey":"{env:FIXTURE_KEY}"},"models":{"fixture-chat":{}}}}}"#,
    );
    file(
        temp.path(),
        ".local/share/opencode/auth.json",
        r#"{"oauth":{"type":"oauth","access":"subscription-token"}}"#,
    );
    let scan = native::scan_at(temp.path(), &|name| {
        (name == "FIXTURE_KEY").then(|| "synthetic-key".into())
    });
    assert_eq!(scan.profiles.len(), 4);
    let direct = scan
        .profiles
        .iter()
        .find(|p| p.public.id == "codex:direct")
        .unwrap();
    assert!(direct.public.importable);
    assert_eq!(direct.public.protocol, ApiProtocol::OpenAiResponses);
    assert_eq!(direct.models, ["fixture-model"]);
    assert_eq!(direct.current_model.as_deref(), Some("fixture-model"));
    assert!(
        scan.profiles
            .iter()
            .filter(|p| p.public.id != "codex:direct")
            .all(|p| p.current_model.is_none())
    );
    assert!(
        !scan
            .profiles
            .iter()
            .find(|p| p.public.id == "codex:helper")
            .unwrap()
            .public
            .importable
    );
    assert!(
        !scan
            .profiles
            .iter()
            .find(|p| p.public.id == "openCode:oauth")
            .unwrap()
            .public
            .importable
    );
    let public =
        serde_json::to_string(&scan.profiles.iter().map(|p| &p.public).collect::<Vec<_>>())
            .unwrap();
    assert!(
        !public.contains("synthetic-key")
            && !public.contains("fixture.invalid")
            && !public.contains("subscription-token")
    );
}

#[test]
fn original_endpoint_change_requires_reimport() {
    let temp = tempfile::tempdir().unwrap();
    file(
        temp.path(),
        ".claude/settings.json",
        r#"{"env":{"ANTHROPIC_BASE_URL":"https://fixture.invalid","ANTHROPIC_AUTH_TOKEN":"synthetic-key","ANTHROPIC_MODEL":"fixture-model"}}"#,
    );
    let candidate = native::scan_at(temp.path(), &|_| None).profiles.remove(0);
    let mut provider = Provider {
        id: uuid::Uuid::new_v4().to_string(),
        name: "测试".into(),
        base_url: candidate.base_url.clone(),
        protocol: candidate.public.protocol.clone(),
        auth_kind: candidate.auth_kind.clone(),
        credential: CredentialRef::Native {
            id: candidate.public.id.clone(),
        },
        models: vec![],
        source: "native".into(),
        tool_catalog_loaded: false,
    };
    assert_eq!(
        &*providers::resolve_candidate(&provider, candidate).unwrap(),
        "synthetic-key"
    );
    provider.base_url = "https://different.invalid".into();
    let candidate = native::scan_at(temp.path(), &|_| None).profiles.remove(0);
    assert!(
        matches!(providers::resolve_candidate(&provider,candidate),Err(e) if e.code == "native_changed")
    );
}

#[test]
fn modern_kimi_and_zcode_select_the_right_models_and_keep_credentials_private() {
    let root = tempfile::tempdir().unwrap();
    let kimi = r#"
default_model = "second"
[providers.custom]
type = "openai_responses"
api_key_env = "FIXTURE_KEY"
base_url = "https://fixture.invalid/v1/"
[providers.account]
type = "kimi"
oauth = { storage = "account" }
[models.first]
provider = "custom"
model = "model-a"
[models.second]
provider = "custom"
model = "model-b"
max_context_size = 32768
capabilities = ["image_in"]
[models.second.overrides]
max_context_size = 65536
"#;
    let zcode = r#"{"config":{"providerConfigRules":{"providerRules":[
        {"providerId":"p","config":{"group":"standard-personal","access":{"type":"api-key","apiKey":"fixture-only"},"api":{"type":"anthropic-messages","baseUrl":"https://fixture.invalid/v1/"},"personalModelIds":["a","off"]}},
        {"providerId":"disabled","enabled":false,"config":{"group":"standard-personal"}}]},
        "modelConfigRules":{"providerModelRules":[{"providerId":"p","modelId":"off","config":{"enabled":false}}],
        "manualProviderModelRules":[{"providerId":"p","modelId":"manual","config":{"properties":{"contextWindow":70000,"inputFormat":{"supportsImage":false}}}}]},
        "defaultModelSelection":{"providerId":"p","modelId":"manual"}}}"#;
    file(root.path(), "relocated/kimi/config.toml", kimi);
    file(root.path(), "relocated/z.json", zcode);
    let env = |key: &str| match key {
        "KIMI_CODE_HOME" => Some(
            root.path()
                .join("relocated/kimi")
                .to_string_lossy()
                .into_owned(),
        ),
        "ZCODE_PERSONAL_PROVIDER_CONFIG_FILE" => Some(
            root.path()
                .join("relocated/z.json")
                .to_string_lossy()
                .into_owned(),
        ),
        "FIXTURE_KEY" => Some("fixture-only".into()),
        _ => None,
    };
    let scan = native::scan_at(root.path(), &env);
    let find = |id: &str| scan.profiles.iter().find(|p| p.public.id == id).unwrap();
    let kimi_profile = find("kimiCode:config:custom");
    assert_eq!(kimi_profile.public.protocol, ApiProtocol::OpenAiResponses);
    assert!(!find("kimiCode:config:account").public.importable);
    assert_eq!(kimi_profile.current_model.as_deref(), Some("model-b"));
    assert_eq!(kimi_profile.models, ["model-a", "model-b"]);
    let caps = &kimi_profile.public.models[1].capabilities;
    assert_eq!(
        (caps.context_window, caps.image_input),
        (Some(65536), Some(true))
    );
    let z = find("zCode:personal:p");
    assert_eq!(z.public.protocol, ApiProtocol::Anthropic);
    assert_eq!(z.models, ["a", "manual"]);
    assert_eq!(z.current_model.as_deref(), Some("manual"));
    let caps = &z.public.models[1].capabilities;
    assert_eq!(
        (caps.context_window, caps.image_input),
        (Some(70000), Some(false))
    );
    for profile in [kimi_profile, z] {
        assert!(profile.public.importable);
        assert_eq!(profile.secret.as_str(), "fixture-only");
        let public = serde_json::to_string(&profile.public).unwrap();
        assert!(!public.contains("fixture-only") && !public.contains("fixture.invalid"));
    }
    assert_eq!(
        std::fs::read_to_string(root.path().join("relocated/z.json")).unwrap(),
        zcode
    );
    assert_eq!(
        std::fs::read_to_string(root.path().join("relocated/kimi/config.toml")).unwrap(),
        kimi
    );
}

#[test]
fn malformed_or_oversized_files_do_not_produce_profiles() {
    let temp = tempfile::tempdir().unwrap();
    file(temp.path(), ".claude/settings.json", "{broken");
    file(
        temp.path(),
        ".codex/config.toml",
        &"x".repeat(1024 * 1024 + 1),
    );
    assert!(native::scan_at(temp.path(), &|_| None).profiles.is_empty());
}

#[test]
fn exposes_all_custom_models_without_requiring_exportable_credentials() {
    let temp = tempfile::tempdir().unwrap();
    file(
        temp.path(),
        ".kimi/config.toml",
        r#"
[providers.custom]
type = "openai_legacy"
base_url = "https://fixture.invalid/v1"
[models.first]
provider = "custom"
model = "region/custom-a"
[models.second]
provider = "custom"
model = "custom-b"
"#,
    );
    file(
        temp.path(),
        ".codex/config.toml",
        r#"
model_provider = "custom"
model = "active-model"
[model_providers.custom]
base_url = "https://fixture.invalid/v1"
[profiles.research]
model = "profile-model"
"#,
    );
    let scan = native::scan_at(temp.path(), &|_| None);
    let kimi = scan
        .profiles
        .iter()
        .find(|p| p.public.runtime_id == "kimiCode")
        .unwrap();
    assert!(!kimi.public.importable);
    assert_eq!(
        kimi.public
            .models
            .iter()
            .map(|m| m.id.as_str())
            .collect::<Vec<_>>(),
        ["region/custom-a", "custom-b"]
    );
    let codex = scan
        .profiles
        .iter()
        .find(|p| p.public.runtime_id == "codex")
        .unwrap();
    assert_eq!(codex.models, ["active-model", "profile-model"]);
}

#[test]
fn reads_harness_qwen_zcode_and_pi_without_exporting_credentials() {
    let temp = tempfile::tempdir().unwrap();
    file(
        temp.path(),
        ".dsh/.credentials.yaml",
        "version: 1\nrefs:\n  TEST_KEY: synthetic-secret\nrecords:\n  oauth: do-not-export\n",
    );
    file(
        temp.path(),
        ".dsh/profiles/web/cordis.patch.yml",
        r#"
- id: llm-pi-ai
  name: '@deepseek-ai/dsh-llm-pi-ai'
  config:
    providers:
      local:
        api: openai-responses
        apiKeyEnv: TEST_KEY
        baseURL: https://fixture.invalid/v1
        models:
          - id: custom-a
            contextWindow: 65536
            input: [text, image]
            reasoningEfforts: {low: low, high: high, max: xhigh}
          - id: custom-b
- id: agent-default-model
  name: '@deepseek-ai/dsh-agent-default-model'
  config: {provider: local, model: custom-b}
"#,
    );
    file(
        temp.path(),
        ".qwen/settings.json",
        r#"{"env":{"TEST_KEY":"synthetic-secret"},"modelProviders":{"openai":[{"id":"custom-a","baseUrl":"https://fixture.invalid/v1","envKey":"TEST_KEY"},{"id":"custom-b","baseUrl":"https://fixture.invalid/v1","envKey":"TEST_KEY"}]}}"#,
    );
    file(
        temp.path(),
        ".zcode/v2/config.json",
        r#"{"provider":{"custom":{"kind":"openai-compatible","enabled":true,"options":{"baseURL":"https://fixture.invalid/v1","apiKey":"synthetic-secret"},"models":{"a":{},"deleted":{}},"zcode":{"deletedModels":["deleted"]}},"disabled":{"kind":"openai","enabled":false}}}"#,
    );
    file(
        temp.path(),
        ".pi/agent/models.json",
        r#"{"providers":{"custom":{"api":"openai-responses","apiKey":"!do-not-run","baseUrl":"https://fixture.invalid/v1","models":[{"id":"a"}]}}}"#,
    );
    let scan = native::scan_at(temp.path(), &|_| None);
    let harness = scan
        .profiles
        .iter()
        .find(|p| p.public.runtime_id == "deepSeekHarness")
        .unwrap();
    assert_eq!(harness.models, ["custom-a", "custom-b"]);
    assert_eq!(harness.current_model.as_deref(), Some("custom-b"));
    assert!(harness.public.importable);
    assert_eq!(
        harness.public.models[0].capabilities.context_window,
        Some(65536)
    );
    assert_eq!(
        harness.public.models[0].capabilities.image_input,
        Some(true)
    );
    assert_eq!(
        scan.profiles
            .iter()
            .filter(|p| p.public.runtime_id == "qwenCode" && p.public.importable)
            .count(),
        2
    );
    assert_eq!(
        scan.profiles
            .iter()
            .find(|p| p.public.runtime_id == "zCode")
            .unwrap()
            .models,
        ["a"]
    );
    assert!(
        !scan
            .profiles
            .iter()
            .find(|p| p.public.runtime_id == "pi")
            .unwrap()
            .public
            .importable
    );
    let public =
        serde_json::to_string(&scan.profiles.iter().map(|p| &p.public).collect::<Vec<_>>())
            .unwrap();
    assert!(
        !public.contains("synthetic-secret")
            && !public.contains("do-not-export")
            && !public.contains("do-not-run")
    );
}
