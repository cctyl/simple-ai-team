//! 设置库（SQLite）：设置面板里的 CLI 类型、模型、超时存这里，不再写回 `config.json`。
//!
//! 分层：`config.json` 只放静态配置（工作区、命令、打回上限等，改动少、需要跟仓库走），
//! 运行期频繁调整的设置落 SQLite（`data/ai-team.db`，已 gitignore）。启动时先读文件、
//! 再用库里的行覆盖同名项，所以配置文件永远是兜底，库是最终生效值。

use crate::config::{AgentSettings, CliKind, Role};
use anyhow::{Context, Result};
use rusqlite::{Connection, params};
use std::path::{Path, PathBuf};

/// 设置库默认目录（相对配置文件所在目录）。
pub const DB_DIR: &str = "data";
/// 设置库默认文件名。
pub const DB_FILE: &str = "ai-team.db";
/// 当前 schema 版本，写在 SQLite 的 `user_version` 里，升版时按序号递增做迁移。
const SCHEMA_VERSION: i64 = 1;

/// 默认设置库路径：`<配置文件目录>/data/ai-team.db`。
pub fn default_db_path(base_dir: &Path) -> PathBuf {
    base_dir.join(DB_DIR).join(DB_FILE)
}

/// 设置库句柄。连接按操作短开短关：写入频率极低，不需要连接池，
/// 也避免把 `rusqlite::Connection`（非 Send/Sync）塞进 axum 的共享状态。
#[derive(Debug, Clone)]
pub struct SettingsStore {
    path: PathBuf,
}

impl SettingsStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn connect(&self) -> Result<Connection> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("创建设置库目录失败：{}", dir.display()))?;
        }
        let conn = Connection::open(&self.path)
            .with_context(|| format!("打开设置库失败：{}", self.path.display()))?;
        // 写操作很稀疏，但读写可能交叉（页面读配置时正好保存），给一点重试窗口。
        conn.busy_timeout(std::time::Duration::from_secs(3))?;
        migrate(&conn)?;
        Ok(conn)
    }

    /// 读取库里的全部角色设置；空表说明用户还没在面板里保存过。
    pub fn load_all(&self) -> Result<Vec<(Role, AgentSettings)>> {
        let conn = self.connect()?;
        let mut stmt = conn.prepare(
            "SELECT role, cli, model, timeout_minutes FROM agent_settings ORDER BY role",
        )?;
        let rows = stmt.query_map([], |row| {
            let role: String = row.get(0)?;
            let cli: String = row.get(1)?;
            let model: Option<String> = row.get(2)?;
            let timeout: Option<i64> = row.get(3)?;
            Ok((role, cli, model, timeout))
        })?;

        let mut items = Vec::new();
        for row in rows {
            let (role, cli, model, timeout) = row?;
            let (Some(role), Some(cli)) = (Role::parse(&role), CliKind::parse(&cli)) else {
                // 库里出现无法识别的行（旧版本或手改过）就跳过，不影响启动。
                continue;
            };
            items.push((
                role,
                AgentSettings {
                    cli,
                    model: model
                        .map(|m| m.trim().to_string())
                        .filter(|m| !m.is_empty()),
                    timeout_minutes: timeout.and_then(|v| u64::try_from(v).ok()),
                },
            ));
        }
        Ok(items)
    }

    /// 整批写入（单事务）：面板一次保存会同时更新 PM 和开发，不能只成功一半。
    pub fn save(&self, items: &[(Role, AgentSettings)]) -> Result<()> {
        let mut conn = self.connect()?;
        let tx = conn.transaction()?;
        let now = crate::state::timestamp();
        {
            let mut stmt = tx.prepare(
                "INSERT INTO agent_settings (role, cli, model, timeout_minutes, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(role) DO UPDATE SET
                     cli = excluded.cli,
                     model = excluded.model,
                     timeout_minutes = excluded.timeout_minutes,
                     updated_at = excluded.updated_at",
            )?;
            for (role, settings) in items {
                stmt.execute(params![
                    role.as_str(),
                    settings.cli.as_str(),
                    settings.model,
                    settings.timeout_minutes.map(|v| v as i64),
                    now,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}

fn migrate(conn: &Connection) -> Result<()> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version < 1 {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS agent_settings (
                 role            TEXT PRIMARY KEY NOT NULL,
                 cli             TEXT NOT NULL,
                 model           TEXT,
                 timeout_minutes INTEGER,
                 updated_at      TEXT NOT NULL
             );",
        )?;
    }
    if version < SCHEMA_VERSION {
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(items: &[(Role, AgentSettings)], role: Role) -> AgentSettings {
        items
            .iter()
            .find(|(r, _)| *r == role)
            .map(|(_, s)| s.clone())
            .expect("设置库里应有该角色")
    }

    fn temp_store(tag: &str) -> SettingsStore {
        let dir = std::env::temp_dir().join(format!(
            "ai-team-store-test-{}-{tag}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        SettingsStore::new(dir.join("data").join("ai-team.db"))
    }

    #[test]
    fn empty_store_loads_nothing() {
        let store = temp_store("empty");
        assert!(store.load_all().unwrap().is_empty());
    }

    #[test]
    fn settings_round_trip_and_overwrite() {
        let store = temp_store("roundtrip");
        let pm = AgentSettings {
            cli: CliKind::Codebuddy,
            model: Some("m-pm".to_string()),
            timeout_minutes: Some(30),
        };
        let dev = AgentSettings {
            cli: CliKind::Pi,
            model: None,
            timeout_minutes: None,
        };
        store
            .save(&[(Role::Pm, pm.clone()), (Role::Dev, dev.clone())])
            .unwrap();

        let loaded = store.load_all().unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(pick(&loaded, Role::Pm), pm);
        assert_eq!(pick(&loaded, Role::Dev), dev);

        // 再存一次是覆盖，不是追加。
        let newer = AgentSettings {
            cli: CliKind::Pi,
            model: Some("m2".to_string()),
            timeout_minutes: Some(45),
        };
        store.save(&[(Role::Pm, newer.clone())]).unwrap();
        let loaded = store.load_all().unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(pick(&loaded, Role::Pm), newer);
        assert_eq!(pick(&loaded, Role::Dev), dev);
    }
}
