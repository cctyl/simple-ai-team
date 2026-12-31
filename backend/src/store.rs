//! 设置库（SQLite）：设置面板里的 CLI 类型与模型存这里，不再写回 `config.json`。
//!
//! 分层：`config.json` 只放静态配置（工作区、命令、打回上限等，改动少、需要跟仓库走），
//! 运行期频繁调整的设置落 SQLite（`data/ai-team.db`，已 gitignore）。启动时先读文件、
//! 再用库里的行覆盖同名项，所以配置文件永远是兜底，库是最终生效值。

use crate::config::{AgentSettings, CliKind, Role};
use crate::skills::{SkillAssignment, SkillSource};
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, params};
use std::path::{Path, PathBuf};

/// 设置库默认目录（相对配置文件所在目录）。
pub const DB_DIR: &str = "data";
/// 设置库默认文件名。
pub const DB_FILE: &str = "ai-team.db";
/// 当前 schema 版本，写在 SQLite 的 `user_version` 里，升版时按序号递增做迁移。
const SCHEMA_VERSION: i64 = 6;

/// 一个会话的聊天草稿：输入框里还没发出去的文字与待发图片路径。
///
/// 图片只存相对会话目录的路径（`input/images/...`），预览地址与文件名都能从
/// 路径推导，少一份会过期的一致性问题。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChatDraft {
    pub text: String,
    pub images: Vec<String>,
}

/// 模型列表缓存表的一行：按 CLI 持久化，后端重启后先展示旧缓存再后台刷新。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredModelList {
    pub cli: String,
    pub models: String,
    pub fetched_at: String,
    pub updated_at: i64,
}

/// 工作区 ID 前缀：`ws-1`、`ws-2`，会话 ID 里也会带上这个序号。
pub const WORKSPACE_ID_PREFIX: &str = "ws-";

/// 技能登记表的一行。
///
/// `workspace_id` 为 `None` 表示全局技能（库里存空字符串，让主键
/// `(name, workspace_id)` 对全局行也能正常去重——SQLite 的 UNIQUE 对 NULL
/// 永远放行）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillRecord {
    pub name: String,
    pub source: SkillSource,
    pub workspace_id: Option<String>,
    pub pm_enabled: bool,
    pub dev_enabled: bool,
    /// 测试角色是否启用（测试只按用例执行，但可以给它配调试/取证类技能）。
    pub test_enabled: bool,
    pub created_at: String,
}

/// 库里表示「全局」的 workspace_id 占位值。
const GLOBAL_WS_KEY: &str = "";

fn ws_key(workspace_id: Option<&str>) -> &str {
    workspace_id.unwrap_or(GLOBAL_WS_KEY)
}

/// 工作区注册表的一行：一个真实的项目目录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRecord {
    pub id: String,
    pub name: String,
    /// `canonicalize` 之后的绝对路径。
    pub path: String,
    pub created_at: String,
    pub last_opened_at: String,
}

/// 从工作区 ID 解析序号（`ws-3` → 3），用于生成不会跨工作区重名的会话目录。
pub fn workspace_seq(id: &str) -> u32 {
    id.strip_prefix(WORKSPACE_ID_PREFIX)
        .and_then(|rest| rest.parse::<u32>().ok())
        .unwrap_or(1)
}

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
        let mut stmt = conn.prepare("SELECT role, cli, model FROM agent_settings ORDER BY role")?;
        let rows = stmt.query_map([], |row| {
            let role: String = row.get(0)?;
            let cli: String = row.get(1)?;
            let model: Option<String> = row.get(2)?;
            Ok((role, cli, model))
        })?;

        let mut items = Vec::new();
        for row in rows {
            let (role, cli, model) = row?;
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
                "INSERT INTO agent_settings (role, cli, model, updated_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(role) DO UPDATE SET
                     cli = excluded.cli,
                     model = excluded.model,
                     updated_at = excluded.updated_at",
            )?;
            for (role, settings) in items {
                stmt.execute(params![
                    role.as_str(),
                    settings.cli.as_str(),
                    settings.model,
                    now,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// 已打开过的工作区，最近打开的排在前面。
    pub fn list_workspaces(&self) -> Result<Vec<WorkspaceRecord>> {
        let conn = self.connect()?;
        read_workspaces(&conn)
    }

    /// 按 ID 取一个工作区。
    pub fn find_workspace(&self, id: &str) -> Result<Option<WorkspaceRecord>> {
        Ok(self
            .list_workspaces()?
            .into_iter()
            .find(|record| record.id == id))
    }

    /// 登记一个目录；已存在时只刷新名称与最近打开时间，不会重复建行。
    ///
    /// 路径比较在 Windows 上大小写不敏感，避免同一目录被登记成两个工作区。
    pub fn upsert_workspace(&self, path: &str, name: &str) -> Result<WorkspaceRecord> {
        let mut conn = self.connect()?;
        let now = crate::state::timestamp();
        if let Some(existing) = read_workspaces(&conn)?.into_iter().find(|record| {
            record.path.replace('\\', "/").to_lowercase() == path.replace('\\', "/").to_lowercase()
        }) {
            conn.execute(
                "UPDATE workspaces SET name = ?1, last_opened_at = ?2 WHERE id = ?3",
                params![name, now, existing.id],
            )?;
            return Ok(WorkspaceRecord {
                name: name.to_string(),
                last_opened_at: now,
                ..existing
            });
        }

        let tx = conn.transaction()?;
        // 序号只增不减：删除工作区后复用旧序号会让会话目录前缀撞车。
        let next: i64 = tx.query_row(
            "SELECT COALESCE(MAX(CAST(SUBSTR(id, 4) AS INTEGER)), 0) + 1 FROM workspaces",
            [],
            |row| row.get(0),
        )?;
        let id = format!("{WORKSPACE_ID_PREFIX}{next}");
        tx.execute(
            "INSERT INTO workspaces (id, name, path, created_at, last_opened_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, name, path, now, now],
        )?;
        tx.commit()?;
        Ok(WorkspaceRecord {
            id,
            name: name.to_string(),
            path: path.to_string(),
            created_at: now.clone(),
            last_opened_at: now,
        })
    }

    /// 按路径查工作区（Windows 下忽略大小写）。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn find_workspace_by_path(&self, path: &str) -> Result<Option<WorkspaceRecord>> {
        let conn = self.connect()?;
        let target = path.replace('\\', "/").to_lowercase();
        Ok(read_workspaces(&conn)?
            .into_iter()
            .find(|record| record.path.replace('\\', "/").to_lowercase() == target))
    }

    /// 只移除注册表里的记录；目录和会话文件都不动。
    pub fn remove_workspace(&self, id: &str) -> Result<bool> {
        let conn = self.connect()?;
        let affected = conn.execute("DELETE FROM workspaces WHERE id = ?1", params![id])?;
        Ok(affected > 0)
    }

    /// 读一个会话的草稿；没存过返回 `None`。
    /// 读取持久化的模型列表缓存（按 CLI 一行）。
    pub fn load_model_lists(&self) -> Result<Vec<StoredModelList>> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare("SELECT cli, models, fetched_at, updated_at FROM model_lists ORDER BY cli")?;
        let rows = stmt.query_map([], |row| {
            Ok(StoredModelList {
                cli: row.get(0)?,
                models: row.get(1)?,
                fetched_at: row.get(2)?,
                updated_at: row.get(3)?,
            })
        })?;
        let mut items = Vec::new();
        for row in rows {
            items.push(row?);
        }
        Ok(items)
    }

    /// 覆盖保存某个 CLI 的模型列表缓存。
    pub fn save_model_list(
        &self,
        cli: CliKind,
        models: &str,
        fetched_at: &str,
        updated_at: i64,
    ) -> Result<()> {
        let conn = self.connect()?;
        conn.execute(
            "INSERT INTO model_lists (cli, models, fetched_at, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(cli) DO UPDATE SET
                 models = excluded.models,
                 fetched_at = excluded.fetched_at,
                 updated_at = excluded.updated_at",
            params![cli.as_str(), models, fetched_at, updated_at],
        )?;
        Ok(())
    }

    pub fn load_draft(&self, task_id: &str) -> Result<Option<ChatDraft>> {
        let conn = self.connect()?;
        let mut stmt = conn.prepare("SELECT text, images FROM chat_drafts WHERE task_id = ?1")?;
        let mut rows = stmt.query_map(params![task_id], |row| {
            let text: String = row.get(0)?;
            let images: String = row.get(1)?;
            Ok((text, images))
        })?;
        let Some(row) = rows.next() else {
            return Ok(None);
        };
        let (text, images) = row?;
        // 图片列表是我们自己写的 JSON；解析失败只当作没有图，不连累文字。
        let images = serde_json::from_str::<Vec<String>>(&images).unwrap_or_default();
        Ok(Some(ChatDraft { text, images }))
    }

    /// 存草稿（覆盖写）。文字与图片都为空时等价于 `clear_draft`，不留空行。
    pub fn save_draft(&self, task_id: &str, text: &str, images: &[String]) -> Result<()> {
        if text.trim().is_empty() && images.is_empty() {
            return self.clear_draft(task_id);
        }
        let images = serde_json::to_string(images)?;
        let conn = self.connect()?;
        conn.execute(
            "INSERT INTO chat_drafts (task_id, text, images, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(task_id) DO UPDATE SET
                 text = excluded.text,
                 images = excluded.images,
                 updated_at = excluded.updated_at",
            params![task_id, text, images, crate::state::timestamp()],
        )?;
        Ok(())
    }

    /// 发送成功后清理与已发消息同文的草稿（多端/旧缓存兜底）。
    /// 只在草稿内容确实等于这条消息时删除，不会误清用户随后新输入的内容。
    pub fn clear_draft_if_text(&self, task_id: &str, sent_text: &str) -> Result<()> {
        let conn = self.connect()?;
        conn.execute(
            "DELETE FROM chat_drafts WHERE task_id = ?1 AND trim(text) = trim(?2)",
            params![task_id, sent_text],
        )?;
        Ok(())
    }

    /// 清掉一个会话的草稿（发送成功、或会话被删除时）。
    pub fn clear_draft(&self, task_id: &str) -> Result<()> {
        let conn = self.connect()?;
        conn.execute(
            "DELETE FROM chat_drafts WHERE task_id = ?1",
            params![task_id],
        )?;
        Ok(())
    }

    // ---------- 技能登记表 ----------

    /// 全部技能登记行（全局 + 各项目的项目级），按创建时间倒序。
    pub fn list_skills(&self) -> Result<Vec<SkillRecord>> {
        let conn = self.connect()?;
        let mut stmt = conn.prepare(
            // 同名技能可能同时有全局与项目级两条（created_at 只到秒），
            // 再按 name、source 排，保证顺序稳定，调用方按名字取值时不会跨秒抖动。
            "SELECT name, source, workspace_id, pm_enabled, dev_enabled, test_enabled, created_at
             FROM skills ORDER BY created_at DESC, name, source",
        )?;
        let rows = stmt.query_map([], |row| {
            let ws: String = row.get(2)?;
            let source: String = row.get(1)?;
            Ok((
                row.get::<_, String>(0)?,
                source,
                ws,
                row.get::<_, i64>(3)? != 0,
                row.get::<_, i64>(4)? != 0,
                row.get::<_, i64>(5)? != 0,
                row.get::<_, String>(6)?,
            ))
        })?;
        let mut items = Vec::new();
        for row in rows {
            let (name, source, ws, pm_enabled, dev_enabled, test_enabled, created_at) = row?;
            let Some(source) = SkillSource::parse(&source) else {
                continue;
            };
            items.push(SkillRecord {
                name,
                source,
                workspace_id: if ws.is_empty() { None } else { Some(ws) },
                pm_enabled,
                dev_enabled,
                test_enabled,
                created_at,
            });
        }
        Ok(items)
    }

    /// 登记一个技能（默认两个角色都不勾选）。同名同来源已存在时报错。
    pub fn insert_skill(
        &self,
        name: &str,
        source: SkillSource,
        workspace_id: Option<&str>,
    ) -> Result<()> {
        let conn = self.connect()?;
        let affected = conn.execute(
            "INSERT INTO skills (name, source, workspace_id, pm_enabled, dev_enabled, test_enabled, created_at)
             VALUES (?1, ?2, ?3, 0, 0, 0, ?4)",
            params![
                name,
                source.as_str(),
                ws_key(workspace_id),
                crate::state::timestamp()
            ],
        );
        match affected {
            Ok(_) => Ok(()),
            Err(rusqlite::Error::SqliteFailure(err, _))
                if err.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                bail!("技能已存在：{name}")
            }
            Err(err) => Err(err.into()),
        }
    }

    /// 删除一条登记行（全局 / 项目级按 workspace_id 区分）。返回是否删到了。
    pub fn delete_skill(&self, name: &str, workspace_id: Option<&str>) -> Result<bool> {
        let conn = self.connect()?;
        let affected = conn.execute(
            "DELETE FROM skills WHERE name = ?1 AND workspace_id = ?2",
            params![name, ws_key(workspace_id)],
        )?;
        Ok(affected > 0)
    }

    /// 更新某技能对 PM / 开发 / 测试的勾选；登记行不存在时按给定来源自动登记
    ///（目录已经在库里的技能，勾选即用，不需要单独的「登记」动作）。
    pub fn set_skill_assign(
        &self,
        name: &str,
        source: SkillSource,
        workspace_id: Option<&str>,
        pm: bool,
        dev: bool,
        test: bool,
    ) -> Result<()> {
        let conn = self.connect()?;
        conn.execute(
            "INSERT INTO skills (name, source, workspace_id, pm_enabled, dev_enabled, test_enabled, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(name, workspace_id) DO UPDATE SET
                 pm_enabled = excluded.pm_enabled,
                 dev_enabled = excluded.dev_enabled,
                 test_enabled = excluded.test_enabled",
            params![
                name,
                source.as_str(),
                ws_key(workspace_id),
                pm as i64,
                dev as i64,
                test as i64,
                crate::state::timestamp()
            ],
        )?;
        Ok(())
    }

    /// 某工作区参与同步与注入的全部登记：全局所有行 + 该工作区的项目级行。
    pub fn assignments_for_workspace(&self, workspace_id: &str) -> Result<Vec<SkillAssignment>> {
        Ok(self
            .list_skills()?
            .into_iter()
            .filter(|record| {
                record.source == SkillSource::Global
                    || record.workspace_id.as_deref() == Some(workspace_id)
            })
            .map(|record| SkillAssignment {
                name: record.name,
                source: record.source,
                pm_enabled: record.pm_enabled,
                dev_enabled: record.dev_enabled,
                test_enabled: record.test_enabled,
            })
            .collect())
    }
}

/// 读工作区表（连接由调用方管理，便于在同一个事务/连接里复用）。
fn read_workspaces(conn: &Connection) -> Result<Vec<WorkspaceRecord>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, path, created_at, last_opened_at
         FROM workspaces ORDER BY last_opened_at DESC, id DESC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(WorkspaceRecord {
            id: row.get(0)?,
            name: row.get(1)?,
            path: row.get(2)?,
            created_at: row.get(3)?,
            last_opened_at: row.get(4)?,
        })
    })?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row?);
    }
    Ok(items)
}

fn migrate(conn: &Connection) -> Result<()> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version < 1 {
        conn.execute_batch(
            // 老库里的 `timeout_minutes` 列已停用：超时机制整体删除，读写都不再涉及它，
            // 残留的列留着不删，省得为一次语义回滚改表。
            "CREATE TABLE IF NOT EXISTS agent_settings (
                 role            TEXT PRIMARY KEY NOT NULL,
                 cli             TEXT NOT NULL,
                 model           TEXT,
                 updated_at      TEXT NOT NULL
             );",
        )?;
    }
    if version < 2 {
        // 工作区注册表：用户打开过的项目目录，一个目录一行。
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS workspaces (
                 id             TEXT PRIMARY KEY NOT NULL,
                 name           TEXT NOT NULL,
                 path           TEXT NOT NULL UNIQUE,
                 created_at     TEXT NOT NULL,
                 last_opened_at TEXT NOT NULL
             );",
        )?;
    }
    if version < 3 {
        // 聊天草稿：一个会话一行，存还没发出去的文字与待发图片路径。
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS chat_drafts (
                 task_id    TEXT PRIMARY KEY NOT NULL,
                 text       TEXT NOT NULL,
                 images     TEXT NOT NULL,
                 updated_at TEXT NOT NULL
             );",
        )?;
    }
    if version < 4 {
        // 技能登记表：全局技能 workspace_id 为空串，项目级为 `ws-N`。
        // 主键 (name, workspace_id) 保证全局同名唯一、各项目级同名互不冲突。
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS skills (
                 name         TEXT NOT NULL,
                 source       TEXT NOT NULL,
                 workspace_id TEXT NOT NULL DEFAULT '',
                 pm_enabled   INTEGER NOT NULL DEFAULT 0,
                 dev_enabled  INTEGER NOT NULL DEFAULT 0,
                 created_at   TEXT NOT NULL,
                 PRIMARY KEY (name, workspace_id)
             );",
        )?;
    }
    if version < 5 {
        // 测试角色也能分配技能：旧库补一列，默认不勾选。
        conn.execute_batch(
            "ALTER TABLE skills ADD COLUMN test_enabled INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    if version < 6 {
        // 模型列表缓存：后端每天 7:00 / 启动后后台刷新，持久化后前端直接读库里的快照。
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS model_lists (
                 cli        TEXT PRIMARY KEY NOT NULL,
                 models     TEXT NOT NULL,
                 fetched_at TEXT NOT NULL,
                 updated_at INTEGER NOT NULL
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
        let dir =
            std::env::temp_dir().join(format!("ai-team-store-test-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        SettingsStore::new(dir.join("data").join("ai-team.db"))
    }

    #[test]
    fn empty_store_loads_nothing() {
        let store = temp_store("empty");
        assert!(store.load_all().unwrap().is_empty());
    }

    #[test]
    fn workspaces_upsert_by_path_and_remove() {
        let store = temp_store("workspaces");
        assert!(store.list_workspaces().unwrap().is_empty());

        let first = store.upsert_workspace("D:/projects/app", "app").unwrap();
        assert_eq!(first.id, "ws-1");
        let second = store
            .upsert_workspace("D:/projects/other", "other")
            .unwrap();
        assert_eq!(second.id, "ws-2");

        // 同一路径再次打开：只更新记录，不新增行（Windows 路径忽略大小写）。
        let again = store
            .upsert_workspace("d:/projects/app", "app renamed")
            .unwrap();
        assert_eq!(again.id, first.id);
        assert_eq!(again.name, "app renamed");
        assert_eq!(store.list_workspaces().unwrap().len(), 2);

        assert_eq!(
            store
                .find_workspace_by_path("D:\\projects\\app")
                .unwrap()
                .map(|record| record.id),
            Some("ws-1".to_string())
        );
        assert_eq!(workspace_seq("ws-1"), 1);
        assert_eq!(workspace_seq("ws-12"), 12);
        assert_eq!(workspace_seq("legacy"), 1);

        assert!(store.remove_workspace("ws-1").unwrap());
        assert!(store.find_workspace("ws-1").unwrap().is_none());
        // 序号只增不减：删掉 ws-1 后新建仍然是 ws-3。
        let third = store
            .upsert_workspace("D:/projects/third", "third")
            .unwrap();
        assert_eq!(third.id, "ws-3");
    }

    #[test]
    fn drafts_round_trip_overwrite_and_clear() {
        let store = temp_store("drafts");
        assert!(store.load_draft("task-ws-1-1").unwrap().is_none());

        store
            .save_draft(
                "task-ws-1-1",
                "写到一半的话",
                &["input/images/a.png".to_string()],
            )
            .unwrap();
        let draft = store.load_draft("task-ws-1-1").unwrap().unwrap();
        assert_eq!(draft.text, "写到一半的话");
        assert_eq!(draft.images, vec!["input/images/a.png".to_string()]);

        // 会话之间互不影响。
        assert!(store.load_draft("task-ws-1-2").unwrap().is_none());

        // 再存是覆盖：文字变了、图没了。
        store.save_draft("task-ws-1-1", "改过的文字", &[]).unwrap();
        let draft = store.load_draft("task-ws-1-1").unwrap().unwrap();
        assert_eq!(draft.text, "改过的文字");
        assert!(draft.images.is_empty());

        // 全空等于清空：不留空行。
        store.save_draft("task-ws-1-1", "  ", &[]).unwrap();
        assert!(store.load_draft("task-ws-1-1").unwrap().is_none());

        // 只有图没有字也是有效草稿。
        store
            .save_draft("task-ws-1-2", "", &["input/images/b.png".to_string()])
            .unwrap();
        assert_eq!(
            store.load_draft("task-ws-1-2").unwrap().unwrap().images,
            vec!["input/images/b.png".to_string()]
        );

        store.clear_draft("task-ws-1-2").unwrap();
        assert!(store.load_draft("task-ws-1-2").unwrap().is_none());

        // 发送兜底：同文草稿被清掉，不同文草稿保留。
        store.save_draft("task-ws-1-1", "发出去的话", &[]).unwrap();
        store
            .clear_draft_if_text("task-ws-1-1", "发出去的话")
            .unwrap();
        assert!(store.load_draft("task-ws-1-1").unwrap().is_none());
        store.save_draft("task-ws-1-1", "还在写", &[]).unwrap();
        store
            .clear_draft_if_text("task-ws-1-1", "别的消息")
            .unwrap();
        assert_eq!(
            store.load_draft("task-ws-1-1").unwrap().unwrap().text,
            "还在写"
        );
    }

    #[test]
    fn skills_register_assign_and_delete_roundtrip() {
        let store = temp_store("skills");
        assert!(store.list_skills().unwrap().is_empty());
        assert!(store.assignments_for_workspace("ws-1").unwrap().is_empty());

        store
            .insert_skill("debugging", SkillSource::Global, None)
            .unwrap();
        store
            .insert_skill("tdd", SkillSource::Global, None)
            .unwrap();
        store
            .insert_skill("git-workflow", SkillSource::Project, Some("ws-2"))
            .unwrap();

        // 全局同名重复登记被拒绝；项目级与全局同名互不冲突。
        assert!(
            store
                .insert_skill("debugging", SkillSource::Global, None)
                .is_err()
        );
        store
            .insert_skill("debugging", SkillSource::Project, Some("ws-1"))
            .unwrap();

        let all = store.list_skills().unwrap();
        assert_eq!(all.len(), 4);
        assert_eq!(
            all.iter()
                .filter(|r| r.source == SkillSource::Global)
                .count(),
            2
        );
        let project = all
            .iter()
            .find(|r| r.name == "debugging" && r.source == SkillSource::Project)
            .unwrap();
        assert_eq!(project.workspace_id.as_deref(), Some("ws-1"));

        // 默认不勾选；ws-1 只看到全局 + 自己的项目级，看不到 ws-2 的。
        let ws1 = store.assignments_for_workspace("ws-1").unwrap();
        assert_eq!(ws1.len(), 3);
        assert!(ws1.iter().all(|a| !a.pm_enabled && !a.dev_enabled));
        let ws2 = store.assignments_for_workspace("ws-2").unwrap();
        assert_eq!(ws2.len(), 3);
        assert!(
            !ws2.iter()
                .any(|a| a.name == "debugging" && a.source == SkillSource::Project),
            "ws-2 不应看到 ws-1 登记的项目级技能"
        );

        // 勾选只影响目标行：全局勾选对所有工作区生效，项目级只影响本工作区。
        store
            .set_skill_assign("debugging", SkillSource::Global, None, true, false, false)
            .unwrap();
        store
            .set_skill_assign(
                "git-workflow",
                SkillSource::Project,
                Some("ws-2"),
                false,
                true,
                false,
            )
            .unwrap();
        // 磁盘上已有但未登记的技能，勾选即自动登记（upsert）。
        store
            .set_skill_assign("hand-made", SkillSource::Global, None, true, true, false)
            .unwrap();
        let hand_made = store
            .assignments_for_workspace("ws-1")
            .unwrap()
            .into_iter()
            .find(|a| a.name == "hand-made")
            .expect("勾选后应自动登记");
        assert!(hand_made.pm_enabled && hand_made.dev_enabled);

        let ws1 = store.assignments_for_workspace("ws-1").unwrap();
        // ws-1 里 debugging 有全局与项目级两条，必须按来源取，否则取到哪条看排序。
        let debug_ws1 = ws1
            .iter()
            .find(|a| a.name == "debugging" && a.source == SkillSource::Global)
            .unwrap();
        assert!(debug_ws1.pm_enabled && !debug_ws1.dev_enabled);
        let ws2 = store.assignments_for_workspace("ws-2").unwrap();
        let git_ws2 = ws2.iter().find(|a| a.name == "git-workflow").unwrap();
        assert!(!git_ws2.pm_enabled && git_ws2.dev_enabled);

        // 删除按 workspace_id 定位：删全局不动项目级，删项目级不动全局。
        assert!(store.delete_skill("debugging", Some("ws-1")).unwrap());
        assert!(
            store
                .list_skills()
                .unwrap()
                .iter()
                .any(|r| r.name == "debugging" && r.source == SkillSource::Global)
        );
        assert!(store.delete_skill("debugging", None).unwrap());
        assert!(
            !store
                .list_skills()
                .unwrap()
                .iter()
                .any(|r| r.name == "debugging")
        );
        assert!(!store.delete_skill("debugging", None).unwrap());
    }

    #[test]
    fn settings_round_trip_and_overwrite() {
        let store = temp_store("roundtrip");
        let pm = AgentSettings {
            cli: CliKind::Codebuddy,
            model: Some("m-pm".to_string()),
        };
        let dev = AgentSettings {
            cli: CliKind::Pi,
            model: None,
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
        };
        store.save(&[(Role::Pm, newer.clone())]).unwrap();
        let loaded = store.load_all().unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(pick(&loaded, Role::Pm), newer);
        assert_eq!(pick(&loaded, Role::Dev), dev);
    }
    #[test]
    fn model_lists_round_trip_and_overwrite() {
        let store = temp_store("models");
        assert!(store.load_model_lists().unwrap().is_empty());

        store
            .save_model_list(
                CliKind::Codebuddy,
                r#"[{"id":"a"}]"#,
                "2026-12-31 07:00",
                1000,
            )
            .unwrap();
        let rows = store.load_model_lists().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].cli, "codebuddy");
        assert_eq!(rows[0].models, r#"[{"id":"a"}]"#);
        assert_eq!(rows[0].fetched_at, "2026-12-31 07:00");
        assert_eq!(rows[0].updated_at, 1000);

        store
            .save_model_list(
                CliKind::Codebuddy,
                r#"[{"id":"b"}]"#,
                "2026-12-31 08:00",
                2000,
            )
            .unwrap();
        let rows = store.load_model_lists().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].models, r#"[{"id":"b"}]"#);
        assert_eq!(rows[0].updated_at, 2000);
    }
}
