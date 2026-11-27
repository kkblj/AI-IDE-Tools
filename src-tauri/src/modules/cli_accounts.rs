//! Local multi-account profiles. Native clients own token refresh inside each profile.
//! Account selection never overwrites another profile or the user's global CLI login.
use super::{account, atomic_write, cli_accounts_native as native, secure_account_storage};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

static LOCK: Mutex<()> = Mutex::new(());
const SCHEMA: &str = "cockpit.cli-accounts";
const MAX_BACKUP_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub id: String,
    pub platform: String,
    pub name: String,
    pub source: String,
    pub created_at: i64,
    pub last_used: Option<i64>,
    #[serde(default)]
    pub import_key: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct Store {
    accounts: Vec<Record>,
    #[serde(default)]
    current: BTreeMap<String, String>,
    #[serde(default)]
    executables: BTreeMap<String, String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountView {
    #[serde(flatten)]
    pub record: Record,
    pub profile_dir: String,
    pub credential_status: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub accounts: Vec<AccountView>,
    pub current_account_id: Option<String>,
    pub executable: Option<String>,
    pub configured_executable: String,
}

#[derive(Serialize)]
pub struct ImportResult {
    pub accounts: Vec<AccountView>,
    pub skipped: usize,
    pub warnings: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Backup {
    schema: String,
    version: u32,
    platform: String,
    accounts: Vec<PortableAccount>,
}
#[derive(Serialize, Deserialize)]
struct PortableAccount {
    name: String,
    files: BTreeMap<String, String>,
}

pub fn root() -> Result<PathBuf, String> {
    Ok(account::get_data_dir()?.join("cli_accounts"))
}

pub fn profile_dir(record: &Record) -> Result<PathBuf, String> {
    native::validate_platform(&record.platform)?;
    uuid::Uuid::parse_str(&record.id).map_err(|_| "账号 ID 无效")?;
    let root = root()?;
    let profile = root.join(&record.platform).join(&record.id);
    reject_links(&root, &profile)?;
    // A client writes below these roots directly. Validate every ancestor as well:
    // e.g. Gemini's `home` or OpenCode's `data` may themselves be a junction even
    // when their .gemini/opencode child is an ordinary directory.
    for directory in [
        native::profile_config_dir(&record.platform, &profile),
        profile.join("data/opencode"),
        profile.join("cache"),
        profile.join("state"),
        profile.join("workspace"),
    ] {
        reject_links(&profile, &directory)?;
    }
    Ok(profile)
}

fn read_store() -> Result<Store, String> {
    let path = root()?.join("accounts.json");
    match fs::read_to_string(&path) {
        Ok(text) => secure_account_storage::deserialize_account_file(&path, &text).map(|(s, _)| s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Store::default()),
        Err(e) => Err(format!("读取 CLI 账号失败: {e}")),
    }
}

fn save_store(store: &Store) -> Result<(), String> {
    private_dir(&root()?)?;
    let text = secure_account_storage::serialize_account_file("cli_accounts", store)?;
    atomic_write::write_string_atomic(&root()?.join("accounts.json"), &text)
}

pub fn private_dir(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|e| format!("创建账号目录失败: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn validate_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 100 || name.chars().any(char::is_control) {
        return Err("账号名称需为 1–100 个字符，且不包含控制字符".into());
    }
    Ok(name.into())
}

fn new_record(platform: &str, name: &str, source: &str) -> Result<Record, String> {
    native::validate_platform(platform)?;
    Ok(Record {
        id: uuid::Uuid::new_v4().to_string(),
        platform: platform.into(),
        name: validate_name(name)?,
        source: source.into(),
        created_at: chrono::Utc::now().timestamp(),
        last_used: None,
        import_key: None,
    })
}

fn file_path(platform: &str, config: &Path, data: &Path, name: &str) -> Result<PathBuf, String> {
    if !native::allowed_file(platform, name) {
        return Err("备份包含不支持的文件路径".into());
    }
    let path = if platform == "opencode" && name.starts_with("data/") {
        data.join(&name[5..])
    } else {
        config.join(name)
    };
    // Refuse existing links/reparse targets, including ancestor links below the supplied root.
    let base = if platform == "opencode" && name.starts_with("data/") {
        data
    } else {
        config
    };
    reject_links(base, &path)?;
    Ok(path)
}

fn reject_links(base: &Path, path: &Path) -> Result<(), String> {
    let relative = path.strip_prefix(base).map_err(|_| "文件超出账号目录")?;
    let mut cursor = base.to_path_buf();
    let candidates =
        std::iter::once(base.to_path_buf()).chain(relative.components().map(|component| {
            cursor.push(component);
            cursor.clone()
        }));
    for cursor in candidates {
        if let Ok(meta) = fs::symlink_metadata(&cursor) {
            if meta.file_type().is_symlink() {
                return Err("账号文件不允许符号链接".into());
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 {
                    return Err("账号文件不允许重解析点".into());
                }
            }
        }
    }
    Ok(())
}

fn profile_paths(record: &Record) -> Result<(PathBuf, PathBuf), String> {
    let profile = profile_dir(record)?;
    Ok((
        native::profile_config_dir(&record.platform, &profile),
        profile.join("data/opencode"),
    ))
}

fn install_files(record: &Record, files: &BTreeMap<String, Vec<u8>>) -> Result<(), String> {
    let (config, data) = profile_paths(record)?;
    // Validate the entire batch before writing any file.
    for (name, bytes) in files {
        file_path(&record.platform, &config, &data, name)?;
        if bytes.len() as u64 > native::MAX_FILE_SIZE {
            return Err("单个账号文件超过 16 MiB".into());
        }
    }
    private_dir(&config)?;
    private_dir(&profile_dir(record)?.join("workspace"))?;
    for (name, bytes) in files {
        let path = file_path(&record.platform, &config, &data, name)?;
        private_dir(path.parent().ok_or("无效文件路径")?)?;
        atomic_write::write_bytes_atomic(&path, bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn text_files(files: BTreeMap<String, String>) -> BTreeMap<String, Vec<u8>> {
    files
        .into_iter()
        .map(|(k, v)| (k, v.into_bytes()))
        .collect()
}

fn capture(
    platform: &str,
    config: &Path,
    data: &Path,
) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut names: Vec<String> = native::file_names(platform)
        .iter()
        .map(|s| (*s).into())
        .collect();
    if platform == "kimi" && config.join("credentials").is_dir() {
        let entries = fs::read_dir(config.join("credentials")).map_err(|e| e.to_string())?;
        for entry in entries {
            let entry = entry.map_err(|e| e.to_string())?;
            let key = format!("credentials/{}", entry.file_name().to_string_lossy());
            if native::allowed_file(platform, &key) {
                names.push(key);
            }
            if names.len() > 128 {
                return Err("凭据文件过多，请选择单个账号目录".into());
            }
        }
    }
    let mut files = BTreeMap::new();
    let mut total = 0;
    for name in names {
        let path = file_path(platform, config, data, &name)?;
        let meta = match fs::metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("无法读取账号文件 {name}: {e}")),
        };
        if !meta.is_file() || meta.len() > native::MAX_FILE_SIZE {
            return Err(format!("账号文件 {name} 无效或超过 16 MiB"));
        }
        let bytes = if name.ends_with(".db") || name.ends_with(".sqlite") {
            // SQLite backup API includes committed WAL records, unlike copying the .db file.
            let conn = rusqlite::Connection::open_with_flags(
                &path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .map_err(|_| "无法打开凭据数据库")?;
            let temp = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
            conn.backup(rusqlite::DatabaseName::Main, temp.path(), None)
                .map_err(|_| "备份凭据数据库失败")?;
            fs::read(temp.path()).map_err(|e| e.to_string())?
        } else {
            fs::read(&path).map_err(|e| format!("读取 {name} 失败: {e}"))?
        };
        total += bytes.len();
        if bytes.len() as u64 > native::MAX_FILE_SIZE || total > MAX_BACKUP_BYTES / 2 {
            return Err("账号配置过大".into());
        }
        files.insert(name, bytes);
    }
    Ok(files)
}

fn contains_credential(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.iter().any(|(key, value)| {
            ([
                "apiKey",
                "api_key",
                "access_token",
                "accessToken",
                "refresh_token",
                "refreshToken",
                "access",
                "refresh",
                "key",
            ]
            .contains(&key.as_str())
                && value.as_str().is_some_and(|v| !v.trim().is_empty()))
                || contains_credential(value)
        }),
        Value::Array(values) => values.iter().any(contains_credential),
        _ => false,
    }
}

fn detected(platform: &str, config: &Path, data: &Path) -> bool {
    // Status reports local credential presence, never claims a server-side token validation.
    let mut names: Vec<String> = native::file_names(platform)
        .iter()
        .map(|s| (*s).into())
        .collect();
    if platform == "kimi" {
        if let Ok(entries) = fs::read_dir(config.join("credentials")) {
            names.extend(
                entries
                    .take(128)
                    .filter_map(Result::ok)
                    .map(|entry| format!("credentials/{}", entry.file_name().to_string_lossy()))
                    .filter(|name| native::allowed_file(platform, name)),
            );
        }
    }
    names.iter().any(|name| {
        let Ok(path) = file_path(platform, config, data, name) else { return false; };
        let Ok(meta) = fs::metadata(&path) else { return false; };
        if !meta.is_file() || meta.len() > native::MAX_FILE_SIZE { return false; }
        if name.ends_with(".db") || name.ends_with(".sqlite") {
            let Ok(path) = file_path(platform, config, data, name) else { return false; };
            let Ok(conn) = rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) else { return false; };
            let query = if platform == "omp" { "SELECT EXISTS(SELECT 1 FROM auth_credentials WHERE disabled_cause IS NULL AND data <> '{}')" }
                else if platform == "openclaw" { "SELECT EXISTS(SELECT 1 FROM auth_profile_store)" } else { return false; };
            return conn.query_row(query, [], |row| row.get::<_, bool>(0)).unwrap_or(false);
        }
        let Ok(bytes) = fs::read(&path) else { return false; };
        let Ok(text) = std::str::from_utf8(&bytes) else { return false; };
        if name == ".env" { return text.lines().filter_map(|l| l.split_once('=')).any(|(k,v)| k.contains("API_KEY") && !v.trim().trim_matches(['\'', '"']).is_empty()); }
        if name.ends_with(".toml") { return text.parse::<toml_edit::Document>().ok().and_then(|d| d.get("providers").cloned()).is_some_and(|v| v.to_string().contains("api_key =")); }
        let value = if name.ends_with(".yml") || name.ends_with(".yaml") { serde_yaml::from_str::<Value>(text).ok() } else { serde_json::from_str::<Value>(text).ok() };
        value.as_ref().is_some_and(contains_credential)
    })
}

fn view(record: Record) -> Result<AccountView, String> {
    let (config, data) = profile_paths(&record)?;
    Ok(AccountView {
        profile_dir: profile_dir(&record)?.to_string_lossy().into_owned(),
        credential_status: if detected(&record.platform, &config, &data) {
            "detected"
        } else if record.platform == "opencode" && data.join("opencode.db").is_file() {
            "client_managed"
        } else {
            "pending"
        },
        record,
    })
}

pub fn list(platform: &str) -> Result<State, String> {
    native::validate_platform(platform)?;
    let _guard = LOCK.lock().map_err(|_| "账号锁不可用")?;
    let store = read_store()?;
    let configured = store.executables.get(platform).cloned().unwrap_or_default();
    Ok(State {
        accounts: store
            .accounts
            .into_iter()
            .filter(|a| a.platform == platform)
            .map(view)
            .collect::<Result<_, _>>()?,
        current_account_id: store.current.get(platform).cloned(),
        executable: resolve_executable(platform, &configured)
            .map(|p| p.to_string_lossy().into_owned()),
        configured_executable: configured,
    })
}

pub fn create(
    platform: &str,
    name: &str,
    api: Option<native::ApiInput>,
) -> Result<AccountView, String> {
    let _guard = LOCK.lock().map_err(|_| "账号锁不可用")?;
    let mut store = read_store()?;
    let record = new_record(
        platform,
        name,
        if api.is_some() { "api_key" } else { "login" },
    )?;
    let files = match api {
        Some(api) => text_files(native::api_files(platform, &api)?),
        None => BTreeMap::new(),
    };
    install_files(&record, &files)?;
    store.accounts.push(record.clone());
    save_store(&store)?;
    view(record)
}

pub fn rename(platform: &str, id: &str, name: &str) -> Result<(), String> {
    let _guard = LOCK.lock().map_err(|_| "账号锁不可用")?;
    let mut store = read_store()?;
    find_mut(&mut store, platform, id)?.name = validate_name(name)?;
    save_store(&store)
}

pub fn remove(platform: &str, id: &str) -> Result<(), String> {
    let _guard = LOCK.lock().map_err(|_| "账号锁不可用")?;
    let mut store = read_store()?;
    find_mut(&mut store, platform, id)?;
    store
        .accounts
        .retain(|a| !(a.platform == platform && a.id == id));
    if store.current.get(platform).is_some_and(|v| v == id) {
        store.current.remove(platform);
    }
    // The user is explicitly told that native sessions stay on disk. Never remove a
    // directory while an independently running official client may still be using it.
    save_store(&store)
}

fn find_mut<'a>(store: &'a mut Store, platform: &str, id: &str) -> Result<&'a mut Record, String> {
    native::validate_platform(platform)?;
    store
        .accounts
        .iter_mut()
        .find(|a| a.platform == platform && a.id == id)
        .ok_or_else(|| "账号不存在或不属于此平台".into())
}

pub fn prepare_launch(platform: &str, id: &str) -> Result<(Record, PathBuf), String> {
    let _guard = LOCK.lock().map_err(|_| "账号锁不可用")?;
    let mut store = read_store()?;
    let record = find_mut(&mut store, platform, id)?.clone();
    let path = resolve_executable(
        platform,
        store
            .executables
            .get(platform)
            .map(String::as_str)
            .unwrap_or_default(),
    )
    .ok_or("未找到此平台的客户端，请先安装或设置可执行文件路径")?;
    Ok((record, path))
}

pub fn mark_launched(platform: &str, id: &str) -> Result<(), String> {
    let _guard = LOCK.lock().map_err(|_| "账号锁不可用")?;
    let mut store = read_store()?;
    find_mut(&mut store, platform, id)?.last_used = Some(chrono::Utc::now().timestamp());
    store.current.insert(platform.into(), id.into());
    save_store(&store)
}

fn executable_file(path: &Path) -> bool {
    if !path.is_absolute() || !path.is_file() {
        return false;
    }
    #[cfg(windows)]
    {
        path.extension().and_then(|s| s.to_str()).is_some_and(|s| {
            ["exe", "cmd", "bat", "com"]
                .iter()
                .any(|e| s.eq_ignore_ascii_case(e))
        })
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(any(windows, unix)))]
    {
        false
    }
}

fn resolve_executable(platform: &str, configured: &str) -> Option<PathBuf> {
    if !configured.is_empty() {
        let path = PathBuf::from(configured);
        return executable_file(&path).then_some(path);
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    if let Some(home) = dirs::home_dir() {
        dirs.extend([
            home.join(".local/bin"),
            home.join(".cargo/bin"),
            home.join(".bun/bin"),
            home.join(".opencode/bin"),
        ]);
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        dirs.push(PathBuf::from(appdata).join("npm"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local).join("hermes/bin"));
    }
    let name = native::binary_name(platform);
    let suffixes = if cfg!(windows) {
        vec![".exe", ".cmd", ".bat", ""]
    } else {
        vec![""]
    };
    dirs.into_iter()
        .flat_map(|dir| {
            suffixes
                .iter()
                .map(move |suffix| dir.join(format!("{name}{suffix}")))
        })
        .find(|p| executable_file(p))
}

pub fn set_executable(platform: &str, executable: &str) -> Result<(), String> {
    native::validate_platform(platform)?;
    let path = executable.trim();
    if !path.is_empty() && !executable_file(Path::new(path)) {
        return Err("请选择客户端的可执行文件（Windows 支持 .exe/.cmd/.bat）".into());
    }
    let _guard = LOCK.lock().map_err(|_| "账号锁不可用")?;
    let mut store = read_store()?;
    store.executables.insert(platform.into(), path.into());
    save_store(&store)
}

pub fn import_local(
    platform: &str,
    name: &str,
    source_dir: Option<&str>,
) -> Result<AccountView, String> {
    native::validate_platform(platform)?;
    let config = match source_dir {
        Some(dir) => PathBuf::from(dir),
        None => native::native_dir(platform)?,
    };
    if !config.is_absolute() || !config.is_dir() {
        return Err("导入目录不存在，请选择客户端的配置目录".into());
    }
    let data = if platform == "opencode" {
        if source_dir.is_some() {
            config
                .parent()
                .and_then(Path::parent)
                .map(|p| p.join("data/opencode"))
                .filter(|p| p.is_dir())
                .unwrap_or_else(|| config.join("data"))
        } else {
            std::env::var_os("XDG_DATA_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .or_else(|| dirs::home_dir().map(|p| p.join(".local/share")))
                .ok_or("无法找到 OpenCode 数据目录")?
                .join("opencode")
        }
    } else {
        config.clone()
    };
    let files = capture(platform, &config, &data)?;
    if files.is_empty() {
        return Err("此目录中没有受支持的登录或配置文件".into());
    }
    let _guard = LOCK.lock().map_err(|_| "账号锁不可用")?;
    let mut store = read_store()?;
    let record = new_record(platform, name, "local")?;
    install_files(&record, &files)?;
    store.accounts.push(record.clone());
    save_store(&store)?;
    view(record)
}

pub fn import_cc_switch(platform: &str, database: Option<&str>) -> Result<ImportResult, String> {
    native::validate_platform(platform)?;
    let path = database
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|p| p.join(".cc-switch/cc-switch.db")))
        .ok_or("无法找到 CC Switch 数据库")?;
    if !path.is_absolute() || !path.is_file() {
        return Err("未找到 CC Switch 数据库。安装目录与数据目录不同，请选择 cc-switch.db".into());
    }
    let connection =
        rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|_| "无法以只读方式打开 CC Switch 数据库")?;
    connection
        .busy_timeout(std::time::Duration::from_secs(3))
        .map_err(|e| e.to_string())?;
    let mut stmt = connection
        .prepare("SELECT id, name, settings_config FROM providers WHERE app_type = ?1 ORDER BY id")
        .map_err(|_| "CC Switch 数据库版本不兼容（缺少 providers 表）")?;
    let rows = stmt
        .query_map([platform], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(|_| "读取 CC Switch 配置失败")?;
    let _guard = LOCK.lock().map_err(|_| "账号锁不可用")?;
    let mut store = read_store()?;
    let mut result = ImportResult {
        accounts: vec![],
        skipped: 0,
        warnings: vec![],
    };
    for row in rows {
        let (id, name, text) = row.map_err(|_| "CC Switch 配置记录损坏")?;
        let import_key = format!("{}:{platform}:{id}", path.to_string_lossy());
        if store
            .accounts
            .iter()
            .any(|a| a.import_key.as_ref() == Some(&import_key))
        {
            result.skipped += 1;
            continue;
        }
        let files = if text.len() <= 1024 * 1024 {
            serde_json::from_str::<Value>(&text)
                .map_err(|_| "配置 JSON 无效".to_string())
                .and_then(|v| native::cc_switch_files(platform, &v))
        } else {
            Err("配置超过大小限制".into())
        };
        match files {
            Ok(files) => {
                let mut record = new_record(platform, &name, "cc_switch")?;
                record.import_key = Some(import_key);
                install_files(&record, &text_files(files))?;
                store.accounts.push(record.clone());
                // Commit each successful import so a later bad row cannot hide earlier imports.
                save_store(&store)?;
                result.accounts.push(view(record)?);
            }
            Err(error) => {
                result.skipped += 1;
                result.warnings.push(format!("{name}: {error}"));
            }
        }
    }
    Ok(result)
}

pub fn export(platform: &str, ids: &[String]) -> Result<String, String> {
    native::validate_platform(platform)?;
    let _guard = LOCK.lock().map_err(|_| "账号锁不可用")?;
    let store = read_store()?;
    let mut accounts = Vec::new();
    for id in ids {
        let record = store
            .accounts
            .iter()
            .find(|a| a.platform == platform && &a.id == id)
            .ok_or("导出账号不存在")?;
        let (config, data) = profile_paths(record)?;
        let files = capture(platform, &config, &data)?;
        accounts.push(PortableAccount {
            name: record.name.clone(),
            files: files
                .into_iter()
                .map(|(k, v)| (k, STANDARD.encode(v)))
                .collect(),
        });
    }
    let json = serde_json::to_string_pretty(&Backup {
        schema: SCHEMA.into(),
        version: 1,
        platform: platform.into(),
        accounts,
    })
    .map_err(|e| e.to_string())?;
    if json.len() > MAX_BACKUP_BYTES {
        return Err("导出文件过大，请分批导出".into());
    }
    Ok(json)
}

pub fn import_json(platform: &str, text: &str) -> Result<Vec<AccountView>, String> {
    native::validate_platform(platform)?;
    if text.len() > MAX_BACKUP_BYTES {
        return Err("备份文件超过 64 MiB".into());
    }
    let backup: Backup = serde_json::from_str(text).map_err(|_| "账号备份格式无效")?;
    if backup.schema != SCHEMA || backup.version != 1 || backup.platform != platform {
        return Err("备份版本或平台不匹配".into());
    }
    if backup.accounts.len() > 500 {
        return Err("请每批导入不超过 500 个账号".into());
    }
    let mut prepared = Vec::new();
    for portable in backup.accounts {
        let record = new_record(platform, &portable.name, "import")?;
        let mut files = BTreeMap::new();
        for (key, encoded) in portable.files {
            if !native::allowed_file(platform, &key) {
                return Err("备份包含非法路径或不支持的文件".into());
            }
            let bytes = STANDARD.decode(encoded).map_err(|_| "备份文件编码无效")?;
            if bytes.len() as u64 > native::MAX_FILE_SIZE {
                return Err("备份中的文件过大".into());
            }
            files.insert(key, bytes);
        }
        prepared.push((record, files));
    }
    let _guard = LOCK.lock().map_err(|_| "账号锁不可用")?;
    let mut store = read_store()?;
    let mut views = Vec::new();
    for (record, files) in prepared {
        install_files(&record, &files)?;
        store.accounts.push(record.clone());
        save_store(&store)?;
        views.push(view(record)?);
    }
    Ok(views)
}

#[cfg(test)]
mod tests {
    use super::*;
    struct TestEnvironment {
        _dir: tempfile::TempDir,
        previous: Option<std::ffi::OsString>,
    }
    impl TestEnvironment {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let previous = std::env::var_os("COCKPIT_TOOLS_TEST_DATA_DIR");
            std::env::set_var("COCKPIT_TOOLS_TEST_DATA_DIR", dir.path());
            Self {
                _dir: dir,
                previous,
            }
        }
    }
    impl Drop for TestEnvironment {
        fn drop(&mut self) {
            if let Some(value) = &self.previous {
                std::env::set_var("COCKPIT_TOOLS_TEST_DATA_DIR", value);
            } else {
                std::env::remove_var("COCKPIT_TOOLS_TEST_DATA_DIR");
            }
        }
    }
    fn api(key: &str) -> native::ApiInput {
        native::ApiInput {
            api_key: key.into(),
            base_url: "https://example.test/v1".into(),
            model: "test-model".into(),
            protocol: "openai".into(),
        }
    }

    #[test]
    fn cli_accounts_roundtrip_isolates_accounts_and_uses_encrypted_index() {
        let _lock = crate::modules::test_support::env_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _env = TestEnvironment::new();
        let a = create("pi", "Account A", Some(api("secret-a"))).unwrap();
        let b = create("pi", "Account B", Some(api("secret-b"))).unwrap();
        assert_ne!(a.profile_dir, b.profile_dir);
        assert_eq!(a.credential_status, "detected");
        let raw = fs::read_to_string(root().unwrap().join("accounts.json")).unwrap();
        assert!(raw.contains("AES-256-GCM"));
        assert!(!raw.contains("Account A"));
        let backup = export("pi", &[a.record.id.clone(), b.record.id.clone()]).unwrap();
        let restored = import_json("pi", &backup).unwrap();
        assert_eq!(restored.len(), 2);
        assert_ne!(restored[0].record.id, a.record.id);
        let first = fs::read_to_string(
            native::profile_config_dir("pi", Path::new(&restored[0].profile_dir))
                .join("models.json"),
        )
        .unwrap();
        assert!(first.contains("secret-a"));
        assert!(!first.contains("secret-b"));
        assert_eq!(list("pi").unwrap().accounts.len(), 4);
        assert!(list("gemini").unwrap().accounts.is_empty());
        assert!(rename("gemini", &a.record.id, "Wrong platform").is_err());
        mark_launched("pi", &b.record.id).unwrap();
        assert_eq!(
            list("pi").unwrap().current_account_id,
            Some(b.record.id.clone())
        );
        remove("pi", &b.record.id).unwrap();
        assert!(list("pi").unwrap().current_account_id.is_none());
        assert!(Path::new(&b.profile_dir).is_dir());
    }

    #[test]
    fn cli_accounts_import_validates_entire_backup_before_writing() {
        let _lock = crate::modules::test_support::env_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _env = TestEnvironment::new();
        let text=serde_json::json!({"schema":SCHEMA,"version":1,"platform":"pi","accounts":[{"name":"ok","files":{"models.json":STANDARD.encode("{}")}}, {"name":"bad","files":{"../escape":STANDARD.encode("secret")}}]}).to_string();
        assert!(import_json("pi", &text).is_err());
        assert!(list("pi").unwrap().accounts.is_empty());
        assert!(!root().unwrap().join("pi").exists());
        assert!(import_json("kimi", &text).is_err());
    }

    #[test]
    fn cli_accounts_cc_switch_import_is_read_only_and_deduplicated() {
        let _lock = crate::modules::test_support::env_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _env = TestEnvironment::new();
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("cc-switch.db");
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE providers(id TEXT,name TEXT,settings_config TEXT,app_type TEXT);",
        )
        .unwrap();
        let config=serde_json::json!({"apiKey":"test-key","baseUrl":"https://example.test/v1","api":"openai-completions","models":[{"id":"model-a","name":"Model A"}]}).to_string();
        conn.execute(
            "INSERT INTO providers VALUES('1','Saved Pi',?1,'pi')",
            [config],
        )
        .unwrap();
        conn.execute("INSERT INTO providers VALUES('2','OAuth','{}','pi')", [])
            .unwrap();
        drop(conn);
        let before = fs::read(&db).unwrap();
        let result = import_cc_switch("pi", db.to_str()).unwrap();
        assert_eq!(result.accounts.len(), 1);
        assert_eq!(result.skipped, 1);
        assert_eq!(fs::read(&db).unwrap(), before);
        let again = import_cc_switch("pi", db.to_str()).unwrap();
        assert!(again.accounts.is_empty());
        assert_eq!(again.skipped, 2);
        assert_eq!(list("pi").unwrap().accounts.len(), 1);
    }

    #[test]
    fn cli_accounts_local_import_leaves_source_unchanged() {
        let _lock = crate::modules::test_support::env_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _env = TestEnvironment::new();
        let source = tempfile::tempdir().unwrap();
        let original = r#"{"anthropic":{"type":"oauth","access":"local-test-token","refresh":"refresh-test-token"}}"#;
        fs::write(source.path().join("auth.json"), original).unwrap();
        fs::write(source.path().join("unrelated.txt"), "do not copy").unwrap();
        let result = import_local("pi", "Imported", source.path().to_str()).unwrap();
        assert_eq!(result.credential_status, "detected");
        assert_eq!(
            fs::read_to_string(source.path().join("auth.json")).unwrap(),
            original
        );
        let config = native::profile_config_dir("pi", Path::new(&result.profile_dir));
        assert!(!config.join("unrelated.txt").exists());
        assert_eq!(
            fs::read_to_string(config.join("auth.json")).unwrap(),
            original
        );
    }

    #[cfg(any(windows, unix))]
    #[test]
    fn cli_accounts_reject_linked_profile_environment_ancestors() {
        let _lock = crate::modules::test_support::env_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _env = TestEnvironment::new();
        let outside = tempfile::tempdir().unwrap();
        fs::create_dir_all(outside.path().join(".gemini")).unwrap();
        fs::create_dir_all(outside.path().join("opencode")).unwrap();
        for (platform, relative) in [("gemini", "home"), ("opencode", "data")] {
            let record = new_record(platform, "Linked profile", "login").unwrap();
            let profile = profile_dir(&record).unwrap();
            private_dir(&profile).unwrap();
            let link = profile.join(relative);
            #[cfg(unix)]
            std::os::unix::fs::symlink(outside.path(), &link).unwrap();
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                let output = std::process::Command::new("cmd.exe")
                    .args(["/d", "/c", "mklink", "/J"])
                    .arg(&link)
                    .arg(outside.path())
                    .creation_flags(0x08000000)
                    .output()
                    .unwrap();
                assert!(
                    output.status.success(),
                    "{}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            assert!(profile_dir(&record).is_err());
            assert!(profile_paths(&record).is_err());
            assert!(install_files(&record, &BTreeMap::new()).is_err());
            // Remove only the test link, never its target directory.
            #[cfg(windows)]
            fs::remove_dir(&link).unwrap();
            #[cfg(unix)]
            fs::remove_file(&link).unwrap();
        }
        assert!(outside.path().join(".gemini").is_dir());
        assert!(outside.path().join("opencode").is_dir());
    }
}
