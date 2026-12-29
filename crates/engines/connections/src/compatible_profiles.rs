//! Explicit one-shot import of public provider routes from CC Switch's default directory.
//! Never load a provider object, account, script, or the complete settings into Rust.
use crate::{Client, ProviderProfile};
use rusqlite::{config::DbConfig, types::ValueRef, Connection, OpenFlags, Row};
use std::{
    fs, io,
    path::{Component, Path},
    time::SystemTime,
};

const DATABASE: &str = "cc-switch.db";
const MAX_BYTES: u64 = 512 * 1024 * 1024;

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

// immutable=1 prevents SQLite from creating auxiliary files, but ignores outstanding
// transactions. Reject those and recheck the original file after the query.
fn snapshot(home: &Path) -> io::Result<Option<(u64, SystemTime)>> {
    if !home.is_absolute() || home.components().any(|c| c == Component::ParentDir) {
        return Err(invalid());
    }
    for dir in home.ancestors().collect::<Vec<_>>().into_iter().rev() {
        match fs::symlink_metadata(dir) {
            Ok(m) if !m.is_dir() || fs_guard::is_redirect(dir, &m)? => return Err(invalid()),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        }
    }
    let path = home.join(DATABASE);
    let db = match fs::symlink_metadata(&path) {
        Ok(m) if m.is_file() && !fs_guard::is_redirect(&path, &m)? && m.len() <= MAX_BYTES => m,
        Ok(_) => return Err(invalid()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    #[cfg(unix)]
    if std::os::unix::fs::MetadataExt::nlink(&db) != 1 {
        return Err(invalid());
    }
    for suffix in ["-wal", "-journal", "-shm"] {
        let sidecar = home.join(format!("{DATABASE}{suffix}"));
        match fs::symlink_metadata(&sidecar) {
            Ok(m) if !m.is_file() || fs_guard::is_redirect(&sidecar, &m)? => return Err(invalid()),
            Ok(m) if suffix != "-shm" && m.len() != 0 => {
                return Err(io::ErrorKind::WouldBlock.into())
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(Some((db.len(), db.modified()?)))
}

/// The caller supplies the application's fixed configuration directory, never a UI path.
pub fn compatible_profiles(home: &Path, client: Client) -> io::Result<Vec<ProviderProfile>> {
    let Some(before) = snapshot(home)? else {
        return Ok(Vec::new());
    };
    let path = home.join(DATABASE).canonicalize()?;
    // Encode the entire native path, including the '?' in Windows verbatim paths.
    let encoded: String =
        url::form_urlencoded::byte_serialize(path.as_os_str().as_encoded_bytes()).collect();
    let uri = format!("file:{}?mode=ro&immutable=1", encoded.replace('+', "%20"));
    let result = read_routes(&uri, client).map_err(|_| invalid());
    if snapshot(home)? != Some(before) {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    result
}

fn read_routes(uri: &str, client: Client) -> rusqlite::Result<Vec<ProviderProfile>> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_URI
        | OpenFlags::SQLITE_OPEN_PRIVATE_CACHE
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    #[cfg(windows)]
    let db = Connection::open_with_flags_and_vfs(uri, flags, "win32-longpath")?;
    #[cfg(not(windows))]
    let db = Connection::open_with_flags(uri, flags)?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_VIEW, false)?;
    db.execute_batch("PRAGMA temp_store=MEMORY; PRAGMA query_only=ON; PRAGMA cell_size_check=ON;")?;
    // Only an ordinary table with actual stored columns, never a view, virtual table
    // or generated expression. Ignore unrelated tables and do not consult indexes.
    let ordinary: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema
                         WHERE type='table' AND name='providers' AND rootpage>0)",
        [],
        |r| r.get(0),
    )?;
    if !ordinary {
        return Ok(Vec::new());
    }
    let valid: bool = db.query_row(
        "SELECT count(*)=3 FROM pragma_table_xinfo('providers', 'main')
          WHERE name IN ('app_type','settings_config','meta') AND hidden=0 AND upper(type)='TEXT'",
        [],
        |r| r.get(0),
    )?;
    if !valid {
        return Ok(Vec::new());
    }
    let (app, projection) = match client {
        Client::ClaudeCode => ("claude", CLAUDE),
        Client::ClaudeDesktop => ("claude-desktop", CLAUDE),
        Client::Antigravity => ("agy", ANTIGRAVITY),
        Client::Codex => ("codex", CODEX),
    };
    // All SQL fragments are literals. CASE keeps malformed JSON out of json_extract.
    let sql = format!(
        "SELECT {projection} FROM main.providers NOT INDEXED
         WHERE CASE
            WHEN app_type COLLATE BINARY IS NOT ?1 THEN 0
            WHEN typeof(settings_config)<>'text' OR octet_length(settings_config)>65536
              OR typeof(meta)<>'text' OR octet_length(meta)>65536 THEN 0
            WHEN NOT json_valid(settings_config) OR NOT json_valid(meta) THEN 0
            WHEN ?1 IN ('claude','claude-desktop') THEN
                coalesce(json_extract(meta,'$.apiFormat'),'anthropic')='anthropic'
                AND (?1='claude' OR coalesce(json_extract(meta,'$.claudeDesktopMode'),'direct')='direct')
            ELSE 1 END
         LIMIT 128"
    );
    let mut query = db.prepare(&sql)?;
    let mut rows = query.query([app])?;
    let mut profiles = Vec::new();
    while let Some(row) = rows.next()? {
        if let Some(profile) = profile(row, client).filter(|p| !profiles.contains(p)) {
            profiles.push(profile);
        }
    }
    Ok(profiles)
}

const CLAUDE: &str = "
    CASE WHEN json_type(settings_config,'$.env.ANTHROPIC_BASE_URL')='text'
        THEN json_extract(settings_config,'$.env.ANTHROPIC_BASE_URL') END,
    CASE WHEN json_type(settings_config,'$.env.ANTHROPIC_MODEL')='text'
        THEN json_extract(settings_config,'$.env.ANTHROPIC_MODEL') END,
    CASE WHEN json_type(settings_config,'$.env.ANTHROPIC_DEFAULT_SONNET_MODEL')='text'
        THEN json_extract(settings_config,'$.env.ANTHROPIC_DEFAULT_SONNET_MODEL') END,
    CASE WHEN json_type(settings_config,'$.env.ANTHROPIC_DEFAULT_OPUS_MODEL')='text'
        THEN json_extract(settings_config,'$.env.ANTHROPIC_DEFAULT_OPUS_MODEL') END,
    CASE WHEN json_type(settings_config,'$.env.ANTHROPIC_DEFAULT_HAIKU_MODEL')='text'
        THEN json_extract(settings_config,'$.env.ANTHROPIC_DEFAULT_HAIKU_MODEL') END,
    CASE WHEN json_type(settings_config,'$.env.CLAUDE_CODE_SUBAGENT_MODEL')='text'
        THEN json_extract(settings_config,'$.env.CLAUDE_CODE_SUBAGENT_MODEL') END";

const ANTIGRAVITY: &str = "
    CASE WHEN json_type(settings_config,'$.env.GOOGLE_GEMINI_BASE_URL')='text'
        THEN json_extract(settings_config,'$.env.GOOGLE_GEMINI_BASE_URL') END,
    CASE WHEN json_type(settings_config,'$.gateway.defaultModel')='text'
        THEN json_extract(settings_config,'$.gateway.defaultModel')
        WHEN json_type(settings_config,'$.gateway.models[0]')='text'
        THEN json_extract(settings_config,'$.gateway.models[0]') END,
    CASE WHEN json_type(settings_config,'$.gateway.wireProtocol') IS NULL THEN 'genai'
        WHEN json_type(settings_config,'$.gateway.wireProtocol')='text'
        THEN json_extract(settings_config,'$.gateway.wireProtocol') END";

// Codex stores TOML text in a separate JSON field. Restrict this to the simple
// single-line template. Only project selectors, provider tables and route fields.
// Skip other sections and ambiguous escaped / multiline input instead of trying
// to interpret arbitrary TOML or returning the original document to the caller.
const CODEX: &str = r#"
    CASE WHEN json_type(settings_config,'$.config')='text'
          AND octet_length(json_extract(settings_config,'$.config'))<=16384
          AND instr(json_extract(settings_config,'$.config'),'\')=0
          AND instr(json_extract(settings_config,'$.config'),'#')=0
          AND instr(json_extract(settings_config,'$.config'),'"""')=0
          AND instr(json_extract(settings_config,'$.config'),char(39,39,39))=0
    THEN (
      SELECT CASE WHEN count(*)<=256 AND max(
            (line<>'' AND line NOT GLOB '[[]model_providers.*]' AND
             (instr(line,'=')<2 OR trim(substr(line,1,instr(line,'=')-1)) GLOB '*[^A-Za-z0-9_-]*'))
            OR trim(substr(line,1,instr(line,'=')-1))='profile'
          )=0
        THEN group_concat(line, char(10) ORDER BY ord) FILTER (
          WHERE line GLOB '[[]model_providers.*]'
             OR trim(substr(line,1,instr(line,'=')-1)) IN ('model_provider','model','model_context_window','base_url','wire_api')
        ) END
      FROM (
        SELECT key AS ord, trim(value, char(9,13,32)) AS line
        FROM json_each('[' || replace(json_quote(json_extract(settings_config,'$.config')), '\n', '","') || ']')
      )
    ) END"#;

fn profile(row: &Row<'_>, client: Client) -> Option<ProviderProfile> {
    let text = |i: usize| match row.get_ref(i).ok()? {
        ValueRef::Text(bytes) => std::str::from_utf8(bytes).ok().filter(|s| !s.is_empty()),
        _ => None,
    };
    if client == Client::Codex {
        return crate::public_import::codex_profile(text(0)?);
    }
    let agy = client == Client::Antigravity;
    let base_url = text(0)?;
    crate::profiles::public_endpoint_url(base_url).ok()?;
    let role = |i| {
        if agy {
            None
        } else {
            text(i).map(str::to_owned)
        }
    };
    let sonnet_model = role(2);
    let model = text(1).or(sonnet_model.as_deref())?.to_owned();
    if base_url.len() > 2048
        || model.len() > 256
        || (!agy && (2..6).any(|i| text(i).is_some_and(|s| s.len() > 256)))
    {
        return None;
    }
    let wire_protocol = if agy {
        match text(2)? {
            wire @ ("openai" | "genai") => Some(wire.to_owned()),
            _ => return None,
        }
    } else {
        None
    };
    Some(ProviderProfile {
        base_url: base_url.to_owned(),
        model,
        sonnet_model,
        opus_model: role(3),
        haiku_model: role(4),
        subagent_model: role(5),
        wire_protocol,
        context_window: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // macOS can expose temp_dir() through /var. Use the physical directory for
    // fixtures so these tests exercise the database and deliberate link checks.
    fn temp_home() -> tempfile::TempDir {
        tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap()
    }

    fn fixture() -> (tempfile::TempDir, Connection) {
        let home = temp_home();
        let db = Connection::open(home.path().join(DATABASE)).unwrap();
        db.execute_batch(
            "CREATE TABLE providers(app_type TEXT, settings_config TEXT, meta TEXT DEFAULT '{}');",
        )
        .unwrap();
        (home, db)
    }

    fn insert(db: &Connection, app: &str, public: serde_json::Value) {
        db.execute(
            "INSERT INTO providers(app_type,settings_config) VALUES(?1,?2)",
            [app, &public.to_string()],
        )
        .unwrap();
    }

    #[test]
    fn active_wal_is_untouched_and_closed_database_can_be_imported() {
        let (home, db) = fixture();
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
            .unwrap();
        insert(
            &db,
            "claude",
            serde_json::json!({"env": {
                "ANTHROPIC_BASE_URL": "https://gateway.example.test",
                "ANTHROPIC_DEFAULT_SONNET_MODEL": "sonnet"
            }}),
        );
        let read_files = || {
            ["", "-wal", "-shm"]
                .map(|suffix| fs::read(home.path().join(format!("{DATABASE}{suffix}"))).unwrap())
        };
        let before = read_files();
        assert!(!before[1].is_empty());
        let scan = || compatible_profiles(home.path(), Client::ClaudeCode);
        assert_eq!(scan().err().unwrap().kind(), io::ErrorKind::WouldBlock);
        assert_eq!(read_files(), before);
        drop(db);
        let path = home.path().join(DATABASE);
        let bytes = fs::read(&path).unwrap();
        let profiles = scan().unwrap();
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].model, "sonnet");
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(fs::read_dir(home.path()).unwrap().count(), 1);
    }

    #[test]
    fn selected_client_only_and_no_side_effects() {
        let (home, db) = fixture();
        let claude = serde_json::json!({"env":{
            "ANTHROPIC_BASE_URL":"https://gateway.example.test",
            "ANTHROPIC_DEFAULT_SONNET_MODEL":"sonnet",
            "ANTHROPIC_DEFAULT_OPUS_MODEL":"opus"
        }});
        insert(&db, "claude", claude.clone());
        insert(&db, "claude-desktop", claude.clone());
        db.execute(
            "UPDATE providers SET meta=?1 WHERE app_type='claude-desktop'",
            [r#"{"claudeDesktopMode":"proxy"}"#],
        )
        .unwrap();
        insert(&db, "claude", claude);
        insert(
            &db,
            "agy",
            serde_json::json!({
                "env":{"GOOGLE_GEMINI_BASE_URL":"https://agy.example.test"},
                "gateway":{"defaultModel":"demo","wireProtocol":"openai"}
            }),
        );
        db.execute_batch(
            "INSERT INTO providers(app_type,settings_config) VALUES('claude','not JSON')",
        )
        .unwrap();
        drop(db);
        let stamp = snapshot(home.path()).unwrap();
        let profiles = compatible_profiles(home.path(), Client::ClaudeCode).unwrap();
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].model, "sonnet");
        assert_eq!(profiles[0].opus_model.as_deref(), Some("opus"));
        assert!(compatible_profiles(home.path(), Client::ClaudeDesktop)
            .unwrap()
            .is_empty());
        let agy = compatible_profiles(home.path(), Client::Antigravity).unwrap();
        assert_eq!(agy.len(), 1);
        assert_eq!(agy[0].wire_protocol.as_deref(), Some("openai"));
        assert_eq!(snapshot(home.path()).unwrap(), stamp);
        assert_eq!(fs::read_dir(home.path()).unwrap().count(), 1);
    }

    #[test]
    fn projects_only_simple_codex_provider_templates() {
        let (home, db) = fixture();
        let config = "model_provider = \"gateway\"\r\nmodel = \"demo\"\r\n\
            [model_providers.gateway]\r\nname = \"example\"\r\n\
            base_url = \"https://gateway.example.test/v1\"\r\nwire_api = \"responses\"\r\n";
        let other = config.replace("demo", "not-an-import");
        for input in [
            config.to_owned(),
            format!("notes = \"\"\"\n{other}\"\"\""),
            format!("{other}\n[other]\nenabled=true"),
            other.replace("responses", "unsupported"),
            other.replace("\"responses\"", "\"unsupported\" # comment"),
        ] {
            insert(&db, "codex", serde_json::json!({"config":input}));
        }
        drop(db);
        let profiles = compatible_profiles(home.path(), Client::Codex).unwrap();
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].model, "demo");
        assert_eq!(profiles[0].base_url, "https://gateway.example.test/v1");
    }

    #[test]
    fn missing_or_unsupported_tables_are_not_consulted_and_pending_writes_are_rejected() {
        let home = temp_home();
        let scan = || compatible_profiles(home.path(), Client::ClaudeCode);
        assert!(scan().unwrap().is_empty());
        assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
        let db = Connection::open(home.path().join(DATABASE)).unwrap();
        db.execute_batch("CREATE VIEW providers AS SELECT 'claude' AS app_type")
            .unwrap();
        drop(db);
        assert!(scan().unwrap().is_empty());
        fs::write(home.path().join("cc-switch.db-wal"), [0]).unwrap();
        assert_eq!(scan().err().unwrap().kind(), io::ErrorKind::WouldBlock);
    }

    #[cfg(unix)]
    #[test]
    fn refuses_linked_database_or_directory() {
        let (source, db) = fixture();
        drop(db);
        let home = temp_home();
        std::os::unix::fs::symlink(source.path().join(DATABASE), home.path().join(DATABASE))
            .unwrap();
        assert!(compatible_profiles(home.path(), Client::ClaudeCode).is_err());
        std::os::unix::fs::symlink(source.path(), home.path().join("link")).unwrap();
        assert!(compatible_profiles(&home.path().join("link"), Client::ClaudeCode).is_err());
    }
}
