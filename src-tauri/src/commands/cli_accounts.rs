use crate::modules::{cli_accounts as accounts, cli_accounts_native as native};

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| format!("账号操作失败: {e}"))?
}

#[tauri::command]
pub async fn cli_accounts_list(platform: String) -> Result<accounts::State, String> {
    blocking(move || accounts::list(&platform)).await
}
#[tauri::command]
pub async fn cli_accounts_create(
    platform: String,
    name: String,
    api: Option<native::ApiInput>,
) -> Result<accounts::AccountView, String> {
    blocking(move || accounts::create(&platform, &name, api)).await
}
#[tauri::command]
pub async fn cli_accounts_rename(
    platform: String,
    account_id: String,
    name: String,
) -> Result<(), String> {
    blocking(move || accounts::rename(&platform, &account_id, &name)).await
}
#[tauri::command]
pub async fn cli_accounts_delete(platform: String, account_id: String) -> Result<(), String> {
    blocking(move || accounts::remove(&platform, &account_id)).await
}
#[tauri::command]
pub async fn cli_accounts_set_executable(
    platform: String,
    executable: String,
) -> Result<(), String> {
    blocking(move || accounts::set_executable(&platform, &executable)).await
}
#[tauri::command]
pub async fn cli_accounts_import_local(
    platform: String,
    name: String,
    source_dir: Option<String>,
) -> Result<accounts::AccountView, String> {
    blocking(move || accounts::import_local(&platform, &name, source_dir.as_deref())).await
}
#[tauri::command]
pub async fn cli_accounts_import_cc_switch(
    platform: String,
    database_path: Option<String>,
) -> Result<accounts::ImportResult, String> {
    blocking(move || accounts::import_cc_switch(&platform, database_path.as_deref())).await
}
#[tauri::command]
pub async fn cli_accounts_export(
    platform: String,
    account_ids: Vec<String>,
) -> Result<String, String> {
    blocking(move || accounts::export(&platform, &account_ids)).await
}
#[tauri::command]
pub async fn cli_accounts_import_json(
    platform: String,
    json_content: String,
) -> Result<Vec<accounts::AccountView>, String> {
    blocking(move || accounts::import_json(&platform, &json_content)).await
}

/// Run the official `kimi login` flow without a terminal: capture the
/// authorization URL it prints, open it in the system browser, then wait for the
/// CLI to finish writing the credentials into the isolated account profile.
#[tauri::command]
pub async fn cli_accounts_browser_login(
    app: tauri::AppHandle,
    platform: String,
    account_id: String,
) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    use tokio::io::{AsyncBufReadExt, BufReader};
    if platform != "kimi" {
        return Err("该平台暂不支持浏览器授权登录".into());
    }
    let (record, binary, profile, env) = {
        let platform = platform.clone();
        let account_id = account_id.clone();
        blocking(move || {
            let (record, binary) = accounts::prepare_launch(&platform, &account_id)?;
            let profile = accounts::profile_dir(&record)?;
            for name in ["config", "data", "cache", "state", "workspace"] {
                accounts::private_dir(&profile.join(name))?;
            }
            let env = native::environment(&platform, &profile);
            Ok((record, binary, profile, env))
        })
        .await?
    };
    let _ = record;
    let mut command = tokio::process::Command::new(&binary);
    command
        .args(native::login_args(&platform))
        .current_dir(profile.join("workspace"));
    for name in native::CLEAR_ENV {
        command.env_remove(name);
    }
    for (key, value) in &env {
        command.env(key, value);
    }
    command
        .env("PYTHONUNBUFFERED", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let mut child = command
        .spawn()
        .map_err(|e| format!("启动 Kimi 登录失败: {e}"))?;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    if let Some(out) = child.stdout.take() {
        let tx = tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(out).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let _ = tx.send(line);
            }
        });
    }
    if let Some(err) = child.stderr.take() {
        let tx = tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(err).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let _ = tx.send(line);
            }
        });
    }
    drop(tx);
    let url_pattern = regex::Regex::new(r#"https?://[^\s"'<>)\]]+"#).map_err(|e| e.to_string())?;
    let started = std::time::Instant::now();
    let total = std::time::Duration::from_secs(15 * 60);
    let url_deadline = std::time::Duration::from_secs(45);
    let mut opened = false;
    let mut tail: Vec<String> = Vec::new();
    let mut stream_open = true;
    loop {
        if started.elapsed() > total {
            let _ = child.kill().await;
            return Err("等待 Kimi 授权超时（15 分钟），请重试".into());
        }
        if !opened && started.elapsed() > url_deadline {
            let _ = child.kill().await;
            return Err(format!(
                "未能从 Kimi 客户端获取授权链接，请改用账号卡片上的终端登录。{}",
                tail.join(" | ")
            ));
        }
        tokio::select! {
            line = rx.recv(), if stream_open => match line {
                Some(line) => {
                    if !opened {
                        if let Some(found) = url_pattern.find(&line) {
                            let url = found.as_str().trim_end_matches(['.', ',', ';']).to_string();
                            app.opener()
                                .open_url(url, None::<String>)
                                .map_err(|e| format!("打开浏览器失败: {e}"))?;
                            opened = true;
                        }
                    }
                    tail.push(line.chars().take(200).collect());
                    if tail.len() > 6 {
                        tail.remove(0);
                    }
                }
                None => stream_open = false,
            },
            status = child.wait() => {
                let status = status.map_err(|e| format!("等待 Kimi 登录失败: {e}"))?;
                if status.success() {
                    return Ok(());
                }
                return Err(format!("Kimi 登录未完成（{status}）。{}", tail.join(" | ")));
            }
            _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => {}
        }
    }
}

#[tauri::command]
pub async fn cli_accounts_launch(
    platform: String,
    account_id: String,
    login: bool,
    working_dir: Option<String>,
) -> Result<(), String> {
    blocking(move || {
        let (record, binary) = accounts::prepare_launch(&platform, &account_id)?;
        let profile = accounts::profile_dir(&record)?;
        let working = working_dir
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| profile.join("workspace"));
        if !working.is_absolute() || !working.is_dir() {
            return Err("工作目录不存在或不是绝对路径".into());
        }
        let env = native::environment(&platform, &profile);
        for name in ["config", "data", "cache", "state"] {
            accounts::private_dir(&profile.join(name))?;
        }
        let mut args = if login {
            native::login_args(&platform).to_vec()
        } else {
            native::run_args(&platform).to_vec()
        };
        if platform == "opencode" && opencode_uses_service(&binary)? {
            // OpenCode 2 otherwise connects every client to one shared server,
            // even when the clients were started with different data directories.
            args.insert(0, "--standalone");
        }
        let command = launch_command(&binary, &working, &env, &args);
        let terminal = crate::modules::config::get_user_config().default_terminal;
        let plan =
            super::codex_instance::terminal::build_codex_terminal_launch_plan(&command, &terminal)?;
        let mut process = std::process::Command::new(&plan.program);
        process.args(&plan.args);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            process.creation_flags(if matches!(plan.program.as_str(), "powershell" | "pwsh") {
                0x00000010
            } else {
                0x08000000
            });
        }
        #[cfg(target_os = "macos")]
        {
            let output = crate::modules::process_timeout::output_with_timeout(
                &mut process,
                std::time::Duration::from_secs(10),
            )
            .map_err(|e| format!("打开终端失败: {e}"))?;
            if !output.status.success() {
                return Err("无法打开所选终端".into());
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let mut child = process.spawn().map_err(|e| format!("打开终端失败: {e}"))?;
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        accounts::mark_launched(&platform, &account_id)
    })
    .await
}

fn opencode_uses_service(binary: &std::path::Path) -> Result<bool, String> {
    let mut command = std::process::Command::new(binary);
    command.arg("--version");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let output = crate::modules::process_timeout::output_with_timeout(
        &mut command,
        std::time::Duration::from_secs(10),
    )
    .map_err(|_| "无法检测 OpenCode 版本，请检查客户端路径")?;
    let text = String::from_utf8_lossy(&output.stdout);
    let version = regex::Regex::new(r"(?m)^(?:opencode\s+)?v?(\d+)\.\d+\.\d+").unwrap();
    let major = version
        .captures(text.trim())
        .and_then(|captures| captures[1].parse::<u32>().ok())
        .ok_or("无法识别 OpenCode 版本，已取消启动以避免连接其他账号的共享服务")?;
    Ok(major >= 2)
}

fn launch_command(
    binary: &std::path::Path,
    working: &std::path::Path,
    env: &std::collections::BTreeMap<String, String>,
    args: &[&str],
) -> String {
    #[cfg(windows)]
    {
        use base64::Engine;
        let quote = |s: &str| format!("'{}'", s.replace('\'', "''"));
        let mut script = String::from("$ErrorActionPreference = 'Stop'\n");
        for name in native::CLEAR_ENV {
            script.push_str(&format!(
                "Remove-Item -LiteralPath 'Env:{name}' -ErrorAction SilentlyContinue\n"
            ));
        }
        for (name, value) in env {
            script.push_str(&format!("$env:{name} = {}\n", quote(value)));
        }
        script.push_str(&format!(
            "Set-Location -LiteralPath {}\n& {} {}\n",
            quote(&working.to_string_lossy()),
            quote(&binary.to_string_lossy()),
            args.iter().map(|s| quote(s)).collect::<Vec<_>>().join(" ")
        ));
        let encoded = base64::engine::general_purpose::STANDARD.encode(
            script
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>(),
        );
        format!("powershell -NoProfile -EncodedCommand {encoded}")
    }
    #[cfg(not(windows))]
    {
        let quote = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
        let clean = native::CLEAR_ENV
            .iter()
            .map(|s| format!("-u {s}"))
            .collect::<Vec<_>>()
            .join(" ");
        let env = env
            .iter()
            .map(|(k, v)| format!("{k}={}", quote(v)))
            .collect::<Vec<_>>()
            .join(" ");
        format!(
            "cd {} && env {clean} {env} {} {}",
            quote(&working.to_string_lossy()),
            quote(&binary.to_string_lossy()),
            args.iter().map(|s| quote(s)).collect::<Vec<_>>().join(" ")
        )
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn cli_accounts_windows_launch_executes_cmd_with_isolated_environment_and_quoted_paths() {
        use std::os::windows::process::CommandExt;

        let temp = tempfile::tempdir().unwrap();
        let tools = temp.path().join("client's tools");
        let working = temp.path().join("project's working directory");
        let profile = temp.path().join("account's profile");
        let config = native::profile_config_dir("pi", &profile);
        for directory in [&tools, &working, &config] {
            std::fs::create_dir_all(directory).unwrap();
        }
        let binary = tools.join("fake cli.cmd");
        std::fs::write(&binary, "@echo off\r\npowershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File \"%~dp0capture.ps1\" %*\r\n").unwrap();
        std::fs::write(tools.join("capture.ps1"), r#"param([Parameter(ValueFromRemainingArguments = $true)][string[]]$CliArgs)
$result = @{ arguments = @($CliArgs); working = (Get-Location).Path; profile = $env:PI_CODING_AGENT_DIR; inheritedKey = $env:OPENAI_API_KEY; inheritedProfile = $env:OMP_PROFILE }
[System.IO.File]::WriteAllText((Join-Path $env:PI_CODING_AGENT_DIR 'observed.json'), ($result | ConvertTo-Json -Depth 5), [System.Text.UTF8Encoding]::new($false))
"#).unwrap();

        let args = ["auth", "login", "--label", "team's space"];
        let command = launch_command(
            &binary,
            &working,
            &native::environment("pi", &profile),
            &args,
        );
        let mut process = std::process::Command::new("powershell");
        process
            .args(["-NoProfile", "-NonInteractive", "-Command", &command])
            .env("OPENAI_API_KEY", "must-not-leak-to-profile")
            .env("OMP_PROFILE", "another-account")
            .creation_flags(0x08000000);
        let output = crate::modules::process_timeout::output_with_timeout(
            &mut process,
            std::time::Duration::from_secs(30),
        )
        .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let captured: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(config.join("observed.json")).unwrap())
                .unwrap();
        assert_eq!(captured["arguments"], serde_json::json!(args));
        assert_eq!(captured["working"], working.to_string_lossy().as_ref());
        assert_eq!(captured["profile"], config.to_string_lossy().as_ref());
        assert!(captured["inheritedKey"].is_null());
        assert!(captured["inheritedProfile"].is_null());
    }
}
