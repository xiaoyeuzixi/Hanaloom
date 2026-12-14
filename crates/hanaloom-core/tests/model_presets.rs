use hanaloom_core::*;

const FLASH: &str = "deepseek-v4.1-flash-1017";
const BASE: &str = "deepseek-v4.1-flash";
const DECEMBER: &str = "deepseek-v4.1-flash-1214";
const PRO: &str = "deepseek-v4-pro-0813";

#[test]
fn catalog_update_and_rollback_survive_restart_and_preserve_overrides() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.db");
    let mut store = Store::open(&path).unwrap();
    let p = provider("https://example.org", &["local", "glm-5.3"]);
    let before = store
        .apply(Mutation {
            expected_revision: 0,
            command: Command::SaveProvider {
                provider: p.clone(),
                runtime_ids: None,
            },
        })
        .unwrap();
    let saved = ModelSettings {
        context_window: Some(88000),
        image_input: Some(false),
        ..binding(&p, "local", FLASH)
    };
    let before = store
        .apply(Mutation {
            expected_revision: before.revision,
            command: Command::ConfigureModel {
                settings: saved.clone(),
            },
        })
        .unwrap();
    let old_turn = before.model_preset(&p, "local");
    let mut update = bundled_preset_catalog().clone();
    update.version = "2099-01-01.1".into();
    update
        .presets
        .iter_mut()
        .find(|p| p.id == "kimi-k3.1-pro")
        .unwrap()
        .context_window = Some(900_000);
    let diff = update.preview(&before).unwrap();
    assert!(diff.available && diff.changed.contains(&"kimi-k3.1-pro".into()));
    assert!(
        store
            .change_preset_catalog(before.revision, Some((update.clone(), "wrong".into())))
            .is_err()
    );
    assert!(
        store
            .change_preset_catalog(
                before.revision - 1,
                Some((update.clone(), diff.digest.clone()))
            )
            .is_err()
    );
    assert_eq!(store.snapshot().unwrap(), before);
    let active = store
        .change_preset_catalog(before.revision, Some((update.clone(), diff.digest.clone())))
        .unwrap();
    assert_eq!(active.model_settings, before.model_settings);
    assert_eq!(active.model_preset(&p, "local").context_window, Some(88000));
    assert_eq!(active.model_preset(&p, "glm-5.3").image_input, Some(false));
    assert_eq!(old_turn.version, PRESET_VERSION);
    assert_eq!(
        active.previous_catalog_version.as_deref(),
        Some(PRESET_VERSION)
    );
    assert_eq!(
        store
            .change_preset_catalog(active.revision, Some((update, diff.digest)))
            .unwrap()
            .revision,
        active.revision
    );
    drop(store);
    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.snapshot().unwrap(), active);
    let restored = store.change_preset_catalog(active.revision, None).unwrap();
    assert_eq!(restored.catalog_version(), PRESET_VERSION);
    assert_eq!(restored.model_settings, vec![saved]);
    assert!(restored.preset_catalog.is_none() && restored.previous_catalog_version.is_none());
    assert!(
        store
            .change_preset_catalog(restored.revision, None)
            .is_err()
    );
}

#[test]
fn invalid_packages_cannot_replace_a_working_catalog() {
    let original = bundled_preset_catalog().clone();
    let encoded = |p: &PresetPackage| serde_json::to_vec(p).unwrap();
    let mut p = original.clone();
    p.presets.push(p.presets[0].clone());
    assert!(PresetPackage::decode(&encoded(&p)).is_err());
    let mut p = original.clone();
    p.presets[0].source_url = "file:///bad".into();
    assert!(PresetPackage::decode(&encoded(&p)).is_err());
    assert!(PresetPackage::decode(&vec![b' '; CATALOG_BYTES + 1]).is_err());
    let mut p = original.clone();
    p.presets.pop();
    assert!(p.preview(&Snapshot::default()).is_err());
    p.version = "2026-12-01.9".into();
    assert!(p.preview(&Snapshot::default()).is_err());
    p.version = "2026-02-31.1".into();
    assert!(PresetPackage::decode(&encoded(&p)).is_err());
    let mut p = original;
    p.schema = 2;
    assert!(PresetPackage::decode(&encoded(&p)).is_err());
}

#[test]
fn catalog_requires_2026_release_evidence_independent_of_check_date() {
    let mut pkg = bundled_preset_catalog().clone();
    assert!(
        pkg.presets
            .iter()
            .all(|p| p.release_date.as_deref().unwrap().starts_with("2026-"))
    );
    pkg.presets.truncate(1);
    let p = provider("https://example.org", &[]);
    let matcher = PresetMatcher::new(&p, &[], reasoning_presets());
    for model in [
        "gpt-4o",
        "cn/deepseek-r1",
        "relay/us-CLAUDE-SONNET-4-5",
        "gemini-2.5-pro",
    ] {
        assert_eq!(matcher.resolve(model).origin, PresetOrigin::Unknown);
        assert!(reasoning_preset(model, &p.protocol).is_none());
    }
    let mut store = Store::open(std::path::Path::new(":memory:")).unwrap();
    pkg.version = "2099-01-01.1".into();
    for date in [
        None,
        Some("2025-12-31"),
        Some("2027-01-01"),
        Some("2026"),
        Some("2026-02-29"),
        Some("2026-13"),
        Some("2026-12-31"),
    ] {
        pkg.presets[0].release_date = date.map(str::to_owned);
        assert!(PresetPackage::decode(&serde_json::to_vec(&pkg).unwrap()).is_err());
        let err = store
            .change_preset_catalog(0, Some((pkg.clone(), String::new())))
            .unwrap_err();
        assert_eq!(err.code, "invalid_catalog");
    }
    assert_eq!(store.snapshot().unwrap(), Snapshot::default());
    for date in ["2026-01", "2026-01-01"] {
        pkg.presets[0].release_date = Some(date.into());
        PresetPackage::decode(&serde_json::to_vec(&pkg).unwrap()).unwrap();
    }
}

#[test]
fn legacy_active_and_rollback_packages_cannot_revive_old_matches() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("legacy.db");
    let mut store = Store::open(&path).unwrap();
    let p = provider("https://example.org", &["local", "CN/local"]);
    let mut old = bundled_preset_catalog().clone();
    old.version = "2099-01-01.1".into();
    old.presets.truncate(1);
    old.presets[0].release_date = None;
    old.presets[0].id = "gpt-4o".into();
    old.presets[0].models = vec!["gpt-4o".into()];
    let state = Snapshot {
        preset_catalog: Some(old.clone()),
        previous_catalog_version: Some(old.version.clone()),
        providers: vec![p.clone()],
        model_settings: vec![binding(&p, "local", "gpt-4o")],
        ..Default::default()
    };
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute(
        "UPDATE app_state SET payload=?1",
        [serde_json::to_string(&state).unwrap()],
    )
    .unwrap();
    db.execute(
        "INSERT INTO previous_preset_catalog VALUES (1,?1)",
        [serde_json::to_string(&old).unwrap()],
    )
    .unwrap();
    assert!(store.change_preset_catalog(0, None).is_err());
    store.adopt_bundled_catalog().unwrap();
    let current = store.snapshot().unwrap();
    assert_eq!(current.catalog_version(), PRESET_VERSION);
    assert!(current.previous_catalog_version.is_none());
    assert_eq!(current.providers, state.providers);
    assert_eq!(current.model_settings, state.model_settings);
    assert_eq!(
        current.model_preset(&p, "local").origin,
        PresetOrigin::Unavailable
    );
    assert_eq!(
        current.model_preset(&p, "CN/local").origin,
        PresetOrigin::Unknown
    );
    store.adopt_bundled_catalog().unwrap();
    assert_eq!(store.snapshot().unwrap(), current);
}

fn provider(url: &str, models: &[&str]) -> Provider {
    Provider {
        id: uuid::Uuid::new_v4().to_string(),
        name: "测试服务".into(),
        base_url: url.into(),
        protocol: ApiProtocol::OpenAiChat,
        auth_kind: AuthKind::ApiKey,
        credential: CredentialRef::None,
        models: models
            .iter()
            .map(|id| ModelEntry {
                id: (*id).into(),
                name: (*id).into(),
                source: "manual".into(),
                capabilities: ModelCapabilities::default(),
            })
            .collect(),
        source: "manual".into(),
        tool_catalog_loaded: false,
    }
}

fn binding(p: &Provider, model: &str, id: &str) -> ModelSettings {
    ModelSettings {
        provider_id: p.id.clone(),
        model_id: model.into(),
        preset_id: Some(id.into()),
        match_prefix_aliases: Some(true),
        context_window: None,
        image_input: None,
    }
}

#[test]
fn floating_aliases_require_the_official_endpoint_and_exact_versions_stay_distinct() {
    let official = provider("https://api.deepseek.com/v1", &[]);
    let matcher = PresetMatcher::new(&official, &[], reasoning_presets());
    assert_eq!(
        matcher.resolve("deepseek-flash").origin,
        PresetOrigin::OfficialAlias
    );
    assert_eq!(matcher.resolve(FLASH).origin, PresetOrigin::Exact);
    assert_eq!(
        matcher.resolve("CN/deepseek-v4.1-flash-1018").origin,
        PresetOrigin::BaseModel
    );
    for url in [
        "https://api.deepseek.com.example.org/v1",
        "http://api.deepseek.com",
        "https://api.deepseek.com:8080",
        "https://api.deepseek.com/proxy",
        "https://api.deepseek.com/v1?upstream=other",
    ] {
        let p = provider(url, &[]);
        let found = PresetMatcher::new(&p, &[], reasoning_presets()).resolve("deepseek-flash");
        assert_eq!(found.origin, PresetOrigin::Suggested);
        assert!(found.preset_id.is_none());
    }
}

#[test]
fn dated_requests_reuse_the_base_model_without_changing_the_request_or_other_versions() {
    let state = Snapshot::default();
    for url in ["https://api.deepseek.com/v1", "https://example.org/v1"] {
        let mut p = provider(url, &[BASE, FLASH, DECEMBER]);
        let matcher = PresetMatcher::new(&p, &[], reasoning_presets());
        let matches = matcher.project(&p.models);
        assert_eq!(matches.len(), 3);
        for (id, target, origin) in [
            (BASE, BASE, PresetOrigin::Exact),
            (FLASH, FLASH, PresetOrigin::Exact),
            (DECEMBER, BASE, PresetOrigin::BaseModel),
        ] {
            let hit = &matches[id].current;
            assert_eq!(hit.origin, origin);
            assert_eq!(hit.preset_id.as_deref(), Some(target));
            assert_eq!(reasoning_preset(id, &p.protocol).unwrap().id, target);
            let native = RunModelPreset::native(&state, id, &p.protocol, None);
            assert_eq!(native.origin, origin);
            assert_eq!(native.definition.unwrap().id, target);
        }
        for name in [
            "vendor/CN-DeepSeek-V4.1-Flash-1214",
            "eu:deepseek-v4.1-flash_1214",
            "deepseek-v4.1-flash-20261214",
            "deepseek-v4.1-flash-2026-12-14",
            "deepseek-v4.1-flash-latest",
        ] {
            let found = matcher.resolve(name);
            assert_eq!(found.origin, PresetOrigin::BaseModel, "{name}");
            assert_eq!(found.preset_id.as_deref(), Some(BASE));
        }
        let exact = matcher.resolve("US/DEEPSEEK-V4.1-FLASH-1017");
        assert_eq!(exact.preset_id.as_deref(), Some(FLASH));
        let year = matcher.resolve("relay/cn-COMMAND-A-PLUS-05-2026-1214");
        assert_eq!(year.preset_id.as_deref(), Some("command-a-plus-05-2026"));
        let base = state.model_preset(&p, BASE);
        let latest = state.model_preset(&p, DECEMBER);
        assert_eq!(latest.definition, base.definition);
        assert_eq!(latest.context_window, Some(1_048_576));
        p.models[2].capabilities.context_window = Some(32000);
        assert_eq!(state.model_preset(&p, DECEMBER).context_window, Some(32000));
        assert_eq!(
            state.model_preset(&p, BASE).context_window,
            base.context_window
        );
    }
}

#[test]
fn date_fallback_preserves_explicit_bindings_protocol_and_variant_boundaries() {
    let p = provider("https://example.org", &[DECEMBER, FLASH]);
    let settings = [binding(&p, DECEMBER, PRO)];
    let matcher = PresetMatcher::new(&p, &settings, reasoning_presets());
    let projected = matcher.project(&p.models);
    let entry = &projected[DECEMBER];
    assert_eq!(entry.current.origin, PresetOrigin::Manual);
    assert_eq!(entry.current.preset_id.as_deref(), Some(PRO));
    let automatic = entry.automatic.as_ref().unwrap();
    assert_eq!(automatic.origin, PresetOrigin::BaseModel);
    assert_eq!(automatic.preset_id.as_deref(), Some(BASE));
    assert_eq!(matcher.resolve(FLASH).preset_id.as_deref(), Some(FLASH));
    assert_eq!(
        matcher.resolve("eu/deepseek-v4.1-flash-1214").origin,
        PresetOrigin::PrefixRule
    );
    assert_eq!(
        matcher
            .resolve("eu/deepseek-v4.1-flash-1215")
            .preset_id
            .as_deref(),
        Some(BASE)
    );
    for id in [
        "deepseek-v4.1-pro-1214",
        "deepseek-v4.1-flash-vision-1214",
        "deepseek-v4.1-flashx-1214",
        "deepseek-v4.2-flash-1214",
        "deepseek-v4.1-flash-2025-12-14",
        "deepseek-v4.1-flash-20251214",
        "deepseek-v4.1-flash-2027-01-01",
        "deepseek-v4.1-flash-0230",
        "deepseek-v4.1-flash-1214-instruct",
        "deepseek-r1-1214",
        "gpt-4o-2026-12-14",
        "xdeepseek-v4.1-flash-1214",
    ] {
        assert_eq!(matcher.resolve(id).origin, PresetOrigin::Unknown, "{id}");
    }
    assert!(reasoning_preset(DECEMBER, &ApiProtocol::Gemini).is_none());
    let native = RunModelPreset::native(&Snapshot::default(), DECEMBER, &ApiProtocol::Gemini, None);
    assert_eq!(native.origin, PresetOrigin::ContextOnly);
    assert_eq!(native.context_window, Some(1_048_576));
    assert_eq!(native.image_input, None);
    assert_eq!(native.output_limit, None);
}

#[test]
fn date_fallback_uses_the_active_catalog_and_handles_conflicts_with_or_without_an_index() {
    let p = provider("https://example.org", &[DECEMBER]);
    let mut entries = reasoning_presets().to_vec();
    let mut second = entries.iter().find(|e| e.id == BASE).unwrap().clone();
    second.id = BASE.to_ascii_uppercase();
    second.models = vec![second.id.clone()];
    entries.push(second);
    let matcher = PresetMatcher::new(&p, &[], &entries);
    let before = matcher.resolve(DECEMBER);
    assert_eq!(before.origin, PresetOrigin::Conflict);
    assert_eq!(before.candidates.len(), 2);
    let many = vec![p.models[0].clone(); 64];
    let indexed = matcher.project(&many);
    assert_eq!(indexed[DECEMBER].current.origin, PresetOrigin::Conflict);
    assert_eq!(indexed[DECEMBER].current.candidates, before.candidates);
    entries.retain(|e| !e.id.eq_ignore_ascii_case(BASE));
    let matcher = PresetMatcher::new(&p, &[], &entries);
    assert_eq!(matcher.resolve(DECEMBER).origin, PresetOrigin::Unknown);
    assert_eq!(matcher.resolve(FLASH).origin, PresetOrigin::Exact);
}

#[test]
fn per_service_rules_handle_conflicts_manual_overrides_and_removal() {
    let p = provider(
        "https://example.org/v1",
        &["CN/demo", "us-demo", "relay:demo", "deepseek-flash"],
    );
    let other = provider("https://example.org/v1", &["relay:demo"]);
    let mut settings = vec![binding(&p, "CN/demo", FLASH), binding(&p, "us-demo", PRO)];
    let matcher = PresetMatcher::new(&p, &settings, reasoning_presets());
    let conflict = matcher.resolve("relay:demo");
    assert_eq!(conflict.origin, PresetOrigin::Conflict);
    assert!(conflict.preset_id.is_none());
    assert_eq!(conflict.candidates.len(), 2);
    assert_eq!(matcher.resolve("CN/demo").preset_id.as_deref(), Some(FLASH));
    assert_eq!(
        matcher.project(&p.models)["CN/demo"]
            .automatic
            .as_ref()
            .unwrap()
            .preset_id
            .as_deref(),
        Some(PRO)
    );
    assert_eq!(
        PresetMatcher::new(&other, &settings, reasoning_presets())
            .resolve("relay:demo")
            .origin,
        PresetOrigin::Unknown
    );
    settings.pop();
    assert_eq!(
        PresetMatcher::new(&p, &settings, reasoning_presets())
            .resolve("relay:demo")
            .origin,
        PresetOrigin::PrefixRule
    );
    settings.clear();
    assert_eq!(
        PresetMatcher::new(&p, &settings, reasoning_presets())
            .resolve("relay:demo")
            .origin,
        PresetOrigin::Unknown
    );
    assert_eq!(
        PresetMatcher::new(&p, &settings, reasoning_presets())
            .resolve("deepseek-flash")
            .candidates,
        [FLASH]
    );
}

#[test]
fn history_preserves_explicit_false_provider_limits_and_missing_legacy_fields() {
    let mut p = provider("https://example.org", &["demo"]);
    p.models[0].capabilities = ModelCapabilities {
        image_input: Some(true),
        context_window: Some(131072),
        max_output_tokens: Some(10000),
        ..Default::default()
    };
    let setting = ModelSettings {
        image_input: Some(false),
        ..binding(&p, "demo", FLASH)
    };
    let mut state = Snapshot {
        providers: vec![p.clone()],
        model_settings: vec![setting],
        ..Default::default()
    };
    let model = UsageModel {
        cli_context_window: None,
        provider_id: p.id.clone(),
        provider_name: p.name.clone(),
        model_id: "demo".into(),
        preset: Some(state.model_preset(&p, "demo")),
    };
    let saved = serde_json::to_string(&model).unwrap();
    state.model_settings[0].preset_id = Some(PRO.into());
    let next = state.model_preset(&p, "demo");
    assert_eq!(next.definition.unwrap().id, PRO);
    let old: UsageModel = serde_json::from_str(&saved).unwrap();
    let old = old.preset.unwrap();
    assert_eq!(old.definition.unwrap().id, FLASH);
    assert_eq!(
        (old.image_input, old.image_source),
        (Some(false), Some(CapabilitySource::User))
    );
    assert_eq!(
        (old.context_window, old.context_source),
        (Some(131072), Some(CapabilitySource::Provider))
    );
    assert_eq!(old.output_limit.as_deref(), Some("10000"));
    let legacy: UsageModel =
        serde_json::from_str(r#"{"providerId":"old","providerName":"old","modelId":"demo"}"#)
            .unwrap();
    assert!(legacy.preset.is_none());
}

#[test]
fn normalized_context_preserves_request_ids_and_resolves_the_right_source() {
    let ids = [
        "CN/openai/US_GPT-6.2-ASTRA",
        "CN.DeepSeek-V4.1-Flash",
        "eu/deepseek-flash",
        "CN/deepseek-v4.1-flash-1018",
        "vendor/gemini-4-carbon",
        "relay/anthropic/claude-opus-5-5",
    ];
    let mut p = provider("https://example.org/v1", &ids);
    let state = Snapshot::default();
    let astra = state.model_preset(&p, ids[0]);
    assert_eq!(astra.origin, PresetOrigin::Normalized);
    assert_eq!(
        astra.definition.unwrap().codex_default_context,
        Some(272_000)
    );
    assert_eq!(astra.context_window, Some(1_050_000));
    assert_eq!(astra.context_source, Some(CapabilitySource::Official));
    let flash = state.model_preset(&p, ids[1]);
    assert_eq!(flash.definition.unwrap().id, "deepseek-v4.1-flash");
    assert_eq!(flash.context_window, Some(1_048_576));
    let alias = state.model_preset(&p, ids[2]);
    assert_eq!(alias.origin, PresetOrigin::Suggested);
    assert!(alias.context_window.is_none());
    assert_eq!(
        state.model_preset(&p, ids[3]).context_window,
        Some(1_048_576)
    );
    let carbon = state.model_preset(&p, ids[4]);
    assert_eq!(carbon.context_window, Some(1_048_576));
    assert_eq!(carbon.context_source, Some(CapabilitySource::Catalog));
    assert!(state.model_effort_allowed(&p, ids[4], &ReasoningEffort::High));
    let claude = state.model_preset(&p, ids[5]);
    assert_eq!(claude.origin, PresetOrigin::ContextOnly);
    assert_eq!(claude.context_window, Some(1_000_000));
    assert!(claude.image_input.is_none() && claude.output_limit.is_none());
    p.models[0].capabilities.context_window = Some(2_000_000);
    assert_eq!(
        state.model_preset(&p, ids[0]).context_window,
        Some(1_050_000)
    );
    p.models[0].capabilities.context_window = Some(131_072);
    assert_eq!(
        state.model_preset(&p, ids[0]).context_source,
        Some(CapabilitySource::Provider)
    );
    let state = Snapshot {
        model_settings: vec![ModelSettings {
            provider_id: p.id.clone(),
            model_id: ids[0].into(),
            context_window: Some(32_768),
            preset_id: None,
            match_prefix_aliases: None,
            image_input: None,
        }],
        ..state
    };
    let manual = state.model_preset(&p, ids[0]);
    assert_eq!(manual.context_source, Some(CapabilitySource::User));
    assert_eq!(manual.context_window, Some(32_768));
    assert_eq!(manual.definition.unwrap().context_window, Some(1_050_000));
}

#[test]
fn bundled_catalog_adoption_preserves_an_intentional_rollback() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("test.db");
    let mut store = Store::open(&path).unwrap();
    let mut old = bundled_preset_catalog().clone();
    old.version = "2026-12-08.1".into();
    old.presets.truncate(1);
    let state = Snapshot {
        preset_catalog: Some(old),
        previous_catalog_version: Some("2026-12-07.1".into()),
        ..Default::default()
    };
    rusqlite::Connection::open(path)
        .unwrap()
        .execute(
            "UPDATE app_state SET payload=?1",
            [serde_json::to_string(&state).unwrap()],
        )
        .unwrap();
    store.adopt_bundled_catalog().unwrap();
    let current = store.snapshot().unwrap();
    assert_eq!(current.catalog_version(), PRESET_VERSION);
    assert!(current.preset_catalog.is_none());
    let restored = store.change_preset_catalog(current.revision, None).unwrap();
    assert_eq!(restored.catalog_version(), "2026-12-08.1");
    store.adopt_bundled_catalog().unwrap();
    assert_eq!(store.snapshot().unwrap(), restored);
}

#[test]
fn external_permission_revision_and_protocol_are_checked_on_every_write() {
    let temp = tempfile::tempdir().unwrap();
    let mut store = Store::open(&temp.path().join("test.db")).unwrap();
    let p = provider("https://example.org", &["demo"]);
    let state = store
        .apply(Mutation {
            expected_revision: 0,
            command: Command::SaveProvider {
                provider: p.clone(),
                runtime_ids: Some(vec!["codex".into(), "pi".into()]),
            },
        })
        .unwrap();
    let settings = binding(&p, "demo", FLASH);
    let configure = |store: &mut Store, expected_revision, settings| {
        store.require_external_collaboration()?;
        store.apply(Mutation {
            expected_revision,
            command: Command::ConfigureModel { settings },
        })
    };
    assert_eq!(
        store.require_external_collaboration().unwrap_err().code,
        "mcp_access"
    );
    store
        .set_external_mcp_access(ExternalMcpAccess::ReadOnly)
        .unwrap();
    store.require_external_access().unwrap();
    assert_eq!(state.tool_models.len(), 2);
    assert_eq!(
        store.require_external_collaboration().unwrap_err().code,
        "mcp_access"
    );
    assert!(configure(&mut store, state.revision, settings.clone()).is_err());
    store
        .set_external_mcp_access(ExternalMcpAccess::Collaborate)
        .unwrap();
    assert!(
        configure(
            &mut store,
            state.revision,
            binding(&p, "demo", "claude-opus-5")
        )
        .is_err()
    );
    let revision = configure(&mut store, state.revision, settings.clone())
        .unwrap()
        .revision;
    assert!(configure(&mut store, state.revision, settings).is_err());
    let current = store.snapshot().unwrap();
    assert_eq!(current.revision, revision);
    assert_eq!(
        PresetMatcher::new(&p, &current.model_settings, reasoning_presets())
            .resolve("demo")
            .preset_id
            .as_deref(),
        Some(FLASH)
    );
    let legacy: ModelSettings = serde_json::from_value(serde_json::json!({
        "providerId": p.id,
        "modelId": "demo",
        "contextWindow": null,
        "imageInput": null
    }))
    .unwrap();
    let cleared = configure(&mut store, revision, legacy).unwrap();
    assert_eq!(
        PresetMatcher::new(&p, &cleared.model_settings, reasoning_presets())
            .resolve("demo")
            .origin,
        PresetOrigin::Unknown
    );
}
