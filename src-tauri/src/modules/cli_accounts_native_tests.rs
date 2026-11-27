use super::*;

fn api(protocol: &str) -> ApiInput {
    ApiInput {
        api_key: "test-secret-123".into(),
        base_url: "https://example.test/v1".into(),
        model: "example-model".into(),
        protocol: protocol.into(),
    }
}

#[test]
fn every_platform_creates_usable_native_configuration() {
    for platform in PLATFORMS {
        let protocol = match platform {
            "gemini" => "gemini",
            "kimi" => "kimi",
            _ => "openai",
        };
        let files = api_files(platform, &api(protocol)).unwrap();
        assert!(!files.is_empty(), "{platform}");
        assert!(files.keys().all(|key| allowed_file(platform, key)));
        assert!(files
            .values()
            .any(|value| value.contains("test-secret-123")));
        for (name, text) in files {
            if name.ends_with(".json") {
                serde_json::from_str::<Value>(&text).unwrap();
            }
            if name.ends_with(".yaml") || name.ends_with(".yml") {
                serde_yaml::from_str::<Value>(&text).unwrap();
            }
            if name.ends_with(".toml") {
                text.parse::<toml_edit::Document>().unwrap();
            }
        }
    }
}

#[test]
fn account_environments_are_disjoint_and_never_override_user_home() {
    let base = std::env::temp_dir();
    for platform in PLATFORMS {
        let first = environment(platform, &base.join("account-one"));
        let second = environment(platform, &base.join("account-two"));
        assert!(!first.is_empty());
        for (key, value) in &first {
            assert!(!["HOME", "USERPROFILE", "CODEX_HOME"].contains(&key.as_str()));
            assert!(value.contains("account-one"));
            assert_ne!(Some(value), second.get(key));
        }
    }
    assert_eq!(
        environment("gemini", &base)["GEMINI_CLI_HOME"],
        base.join("home").to_string_lossy()
    );
}

#[test]
fn backup_paths_cannot_escape_or_install_hooks_and_executables() {
    for platform in PLATFORMS {
        for path in [
            "../auth.json",
            "/auth.json",
            "C:/auth.json",
            "credentials/../../evil.json",
            "credentials\\evil.json",
            "credentials/test.json:evil",
            "hooks.json",
            "launch.ps1",
            "config/../auth.json",
        ] {
            assert!(!allowed_file(platform, path), "{platform}: {path}");
        }
    }
    assert!(allowed_file("kimi", "credentials/kimi-code.json"));
    assert!(!allowed_file("gemini", "credentials/kimi-code.json"));
}

#[test]
fn api_input_rejects_invalid_endpoints_and_newlines() {
    for endpoint in [
        "file:///tmp/key",
        "https://user:secret@example.test",
        "https://example.test?key=secret",
        "example.test",
    ] {
        let mut value = api("openai");
        value.base_url = endpoint.into();
        assert!(api_files("opencode", &value).is_err());
    }
    let mut value = api("gemini");
    value.api_key = "key\nOTHER_KEY=bad".into();
    assert!(api_files("gemini", &value).is_err());
    assert!(api_files("gemini", &api("openai")).is_err());
}

#[test]
fn cc_switch_provider_shapes_preserve_models_and_protocols() {
    let hermes = json!({"name":"old","base_url":"https://example.test/v1","api_key":"test-key","api_mode":"anthropic_messages","models":[{"id":"model-a","context_length":200000}]});
    let files = cc_switch_files("hermes", &hermes).unwrap();
    let config: Value = serde_yaml::from_str(&files["config.yaml"]).unwrap();
    assert_eq!(config["model"]["provider"], "cockpit");
    assert_eq!(
        config["custom_providers"][0]["api_mode"],
        "anthropic_messages"
    );
    assert_eq!(
        config["custom_providers"][0]["models"]["model-a"]["context_length"],
        200000
    );
    let opencode = json!({"npm":"@ai-sdk/anthropic","options":{"apiKey":"test-key","baseURL":"https://example.test"},"models":{"model-a":{"name":"A","limit":{"context":100000}}}});
    let files = cc_switch_files("opencode", &opencode).unwrap();
    let config: Value = serde_json::from_str(&files["opencode.json"]).unwrap();
    assert_eq!(config["provider"]["cockpit"], opencode);
    assert_eq!(config["model"], "cockpit/model-a");
}

#[test]
fn cc_switch_official_login_references_are_not_misrepresented_as_credentials() {
    assert!(cc_switch_files("gemini", &json!({"env":{}})).is_err());
    assert!(cc_switch_files("kimi",&json!({"provider":{"oauth":{"key":"oauth/kimi-code"}},"models":{"kimi":{"model":"kimi-code"}}})).is_err());
}

#[test]
fn kimi_cc_switch_import_preserves_native_provider_and_all_models() {
    for provider_type in [
        "kimi",
        "openai",
        "openai_responses",
        "anthropic",
        "google-genai",
        "vertexai",
    ] {
        let config = json!({
            "provider": {
                "type": provider_type,
                "api_key": "test-key",
                "base_url": "https://example.test/v1",
                "custom_headers": {"X-Team.Name": "team's project"}
            },
            "models": {
                "first/model.v1": {
                    "provider": "old-provider",
                    "model": "model.v1",
                    "max_context_size": 262144,
                    "capabilities": ["image_in", "video_in"],
                    "overrides": {"default_effort": "high", "temperature": 0.7}
                },
                "second/model": {"model": "model-2", "max_context_size": 32768}
            }
        });
        let files = cc_switch_files("kimi", &config).unwrap();
        let document = files["config.toml"].parse::<toml_edit::Document>().unwrap();
        assert_eq!(document["default_model"].as_str(), Some("first/model.v1"));
        assert_eq!(
            document["providers"]["cockpit"]["type"].as_str(),
            Some(provider_type)
        );
        assert_eq!(
            document["providers"]["cockpit"]["custom_headers"]["X-Team.Name"].as_str(),
            Some("team's project")
        );
        assert_eq!(
            document["models"]["first/model.v1"]["provider"].as_str(),
            Some("cockpit")
        );
        assert_eq!(
            document["models"]["second/model"]["provider"].as_str(),
            Some("cockpit")
        );
        assert_eq!(
            document["models"]["first/model.v1"]["max_context_size"].as_integer(),
            Some(262144)
        );
        assert_eq!(
            document["models"]["first/model.v1"]["capabilities"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            document["models"]["first/model.v1"]["overrides"]["default_effort"].as_str(),
            Some("high")
        );
    }
}
