//! 技能（Skills）：存储扫描、工作区副本同步、提示词简介清单。
//!
//! 设计见 `docs/技能机制设计.md`。核心不变量：
//! - 全局库（`backend/data/skills/`）只是母本，agent 永远只读工作区内的副本；
//! - 项目级技能目录同步时从不触碰，只随用户的显式删除移除；
//! - 提示词清单以磁盘实际扫描为准，磁盘上不存在的不列。

use crate::config::Role;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// 技能来源：全局库复制而来，或项目级原生存放。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkillSource {
    Global,
    Project,
}

impl SkillSource {
    /// 落库与 API 使用的标识。
    pub fn as_str(self) -> &'static str {
        match self {
            SkillSource::Global => "global",
            SkillSource::Project => "project",
        }
    }

    pub fn parse(raw: &str) -> Option<SkillSource> {
        match raw {
            "global" => Some(SkillSource::Global),
            "project" => Some(SkillSource::Project),
            _ => None,
        }
    }
}

/// 一条分配记录：某技能在某工作区对某角色是否启用。
/// 同步时传入「全部登记记录」（含未勾选的），以便识别残留副本与项目级目录。
#[derive(Clone, Debug)]
pub struct SkillAssignment {
    pub name: String,
    pub source: SkillSource,
    pub pm_enabled: bool,
    pub dev_enabled: bool,
    pub test_enabled: bool,
}

impl SkillAssignment {
    pub fn enabled_for(&self, role: Role) -> bool {
        match role {
            Role::Pm => self.pm_enabled,
            Role::Dev => self.dev_enabled,
            Role::Test => self.test_enabled,
        }
    }
}

/// 从 `SKILL.md` 头部解析出的元信息。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillMeta {
    pub name: String,
    pub description: String,
}

/// 解析 `SKILL.md` 头部 frontmatter（`---` 块内的 `name:` / `description:` 行）。
/// 无 frontmatter 时返回 `None`；缺 `description` 时留空。
pub fn parse_skill_md(content: &str) -> Option<SkillMeta> {
    let body = content.trim_start().strip_prefix("---")?;
    let end = body.find("---")?;
    let mut name: Option<String> = None;
    let mut description = String::new();
    for line in body[..end].lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("name:") {
            name = Some(value.trim().to_string());
        } else if let Some(value) = line.strip_prefix("description:") {
            description = value.trim().to_string();
        }
    }
    let name = name?;
    Some(SkillMeta { name, description })
}

/// 全局库目录：`<backend>/data/skills/`（与设置库同目录策略）。
pub fn global_skills_dir(base_dir: &Path) -> PathBuf {
    // base_dir 可能是相对服务进程工作目录的（如 `./data/skills`）：
    // 展示给用户、写进提示词的一律转成绝对路径，否则按字面会找错目录。
    let dir = base_dir.join("data").join("skills");
    std::path::absolute(&dir).unwrap_or(dir)
}

/// 工作区副本目录：`<项目>/.ai-team/skills/`（PM 的工作目录内）。
pub fn workspace_skills_dir(meta_root: &Path) -> PathBuf {
    meta_root.join("skills")
}

/// 一次工作区同步的结果快照（右侧面板展示用）。
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillSyncStatus {
    pub at: String,
    pub ok: bool,
    pub message: String,
}

/// 同步一个工作区的技能副本并返回结果；调用方负责落状态与异步调度。
pub fn sync_workspace(
    global_dir: &Path,
    meta_root: &Path,
    assignments: &[SkillAssignment],
) -> Result<(), anyhow::Error> {
    rebuild_workspace(&workspace_skills_dir(meta_root), global_dir, assignments)?;
    Ok(())
}

/// 技能名合法性：非空、长度上限 64，只允许字母数字（含中文）、连字符与下划线。
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name.chars().count() <= 64
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
}

/// 一次工作区副本重建的结果。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RebuildReport {
    /// 本次复制（覆盖）的全局技能名。
    pub copied: Vec<String>,
    /// 清理掉的残留副本名（上次由框架写入、本次不再需要）。
    pub removed: Vec<String>,
    /// 因与项目级技能（或用户手放目录）同名而跳过复制的全局技能名。
    pub skipped_project_conflict: Vec<String>,
}

/// 同步清单文件名：记录「上次由框架写入的全局副本」。
///
/// 有了它，重建才能区分三种同样长的名字：自己写的副本（可清理、可覆盖）、
/// 项目级技能目录、用户手工放进来的目录（后两者永不触碰）。只靠登记行不够——
/// 删除全局技能时登记行也一起删了，副本会从此变成「陌生目录」永久残留。
const MANIFEST_FILE: &str = ".sync-manifest.json";

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct SyncManifest {
    #[serde(default)]
    names: Vec<String>,
}

/// 读取工作区里「框架自己写入的副本」名单；没有清单时为空。
pub fn owned_copies(skills_dir: &Path) -> Vec<String> {
    std::fs::read_to_string(skills_dir.join(MANIFEST_FILE))
        .ok()
        .and_then(|text| serde_json::from_str::<SyncManifest>(&text).ok())
        .map(|manifest| manifest.names)
        .unwrap_or_default()
}

fn write_manifest(skills_dir: &Path, names: &[String]) -> anyhow::Result<()> {
    let manifest = SyncManifest {
        names: names.to_vec(),
    };
    std::fs::write(
        skills_dir.join(MANIFEST_FILE),
        serde_json::to_string_pretty(&manifest)?,
    )?;
    Ok(())
}

/// 把「该工作区应得的技能」在工作区副本目录里重建一遍：
/// 1. 复制（覆盖）所有启用的全局技能；
/// 2. 与项目级技能或用户手放目录同名的全局技能跳过复制（项目级优先）；
/// 3. 清理「上次由框架写入、本次不再需要」的副本；
/// 4. 项目级技能目录与用户手放的目录一律不触碰（即使全局同名、即使全局未启用）。
pub fn rebuild_workspace(
    skills_dir: &Path,
    global_dir: &Path,
    assignments: &[SkillAssignment],
) -> anyhow::Result<RebuildReport> {
    std::fs::create_dir_all(skills_dir)?;
    let mut report = RebuildReport::default();

    let manifest = owned_copies(skills_dir);
    // 登记为项目级的 + 磁盘上存在但不在清单里的（用户手工放的），都按项目级对待。
    let mut project_like: HashSet<String> = assignments
        .iter()
        .filter(|a| a.source == SkillSource::Project)
        .map(|a| a.name.clone())
        .collect();
    for entry in std::fs::read_dir(skills_dir)?.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if entry.path().is_dir() && !manifest.contains(&name) {
            project_like.insert(name);
        }
    }
    // 本次应得的：任一角色勾选的全局技能（副本共享，角色过滤在清单阶段做）。
    let desired: HashSet<String> = assignments
        .iter()
        .filter(|a| {
            a.source == SkillSource::Global && (a.pm_enabled || a.dev_enabled || a.test_enabled)
        })
        .map(|a| a.name.clone())
        .collect();

    // 清理残留：清单里、本次不需要、也不是项目级的目录。删除全局技能后
    // 登记行虽已消失，但清单还记着它，所以副本能被正确回收。
    let mut removed: Vec<String> = Vec::new();
    for name in &manifest {
        if desired.contains(name) || project_like.contains(name) {
            continue;
        }
        let dir = skills_dir.join(name);
        if dir.is_dir() {
            std::fs::remove_dir_all(&dir)?;
            removed.push(name.clone());
        }
    }

    // 复制（覆盖）应得的全局技能；项目级同名时跳过，绝不覆盖用户数据。
    let mut copied: Vec<String> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    for name in &desired {
        if project_like.contains(name) {
            skipped.push(name.clone());
            continue;
        }
        let from = global_dir.join(name);
        anyhow::ensure!(from.is_dir(), "全局库缺少技能目录：{}", from.display());
        copy_dir(&from, &skills_dir.join(name))?;
        copied.push(name.clone());
    }

    copied.sort();
    removed.sort();
    skipped.sort();
    // 清单只记本次真正写入的副本：被清理的、跳过的一并移除，下一次不会误判。
    write_manifest(skills_dir, &copied)?;
    report.copied = copied;
    report.removed = removed;
    report.skipped_project_conflict = skipped;
    Ok(report)
}

/// 递归复制目录（覆盖已存在的同名文件）。
fn copy_dir(from: &Path, to: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)?.flatten() {
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// 生成提示词里的技能简介清单：只列「该角色已启用且磁盘上真实存在」的技能，
/// 每条一行，含名字、简介与 `SKILL.md` 绝对路径。无匹配时返回空（调用方不注入）。
///
/// 同名技能可能同时登记为全局与项目级：磁盘上只有一份（项目级优先），
/// 清单也只输出一条，否则提示词里会出现指向同一路径的重复行。
pub fn brief_lines(skills_dir: &Path, assignments: &[SkillAssignment], role: Role) -> Vec<String> {
    let mut lines = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    // 项目级先遍历：同名时保留项目级那一条（与同步时的优先级一致）。
    let ordered = assignments
        .iter()
        .filter(|a| a.source == SkillSource::Project)
        .chain(
            assignments
                .iter()
                .filter(|a| a.source == SkillSource::Global),
        );
    for entry in ordered {
        if !entry.enabled_for(role) || !seen.insert(entry.name.as_str()) {
            continue;
        }
        let skill_md = skills_dir.join(&entry.name).join("SKILL.md");
        if !skill_md.is_file() {
            continue;
        }
        let content = std::fs::read_to_string(&skill_md).unwrap_or_default();
        let Some(meta) = parse_skill_md(&content) else {
            continue;
        };
        lines.push(format!(
            "- {} — {}（{}）",
            entry.name,
            meta.description,
            skill_md.display()
        ));
    }
    lines
}

/// 技能目录的展示信息（设置页与右侧面板共用）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillBrief {
    pub name: String,
    pub description: String,
    /// 目录内文件总数（含子目录里的）。
    pub files: usize,
}

/// 扫描目录下全部「含 SKILL.md 的子目录」，按名字排序。名字以目录名为准。
pub fn scan_skills(dir: &Path) -> Vec<SkillBrief> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let skill_md = path.join("SKILL.md");
        if !path.is_dir() || !skill_md.is_file() {
            continue;
        }
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let content = std::fs::read_to_string(&skill_md).unwrap_or_default();
        let description = parse_skill_md(&content)
            .map(|meta| meta.description)
            .unwrap_or_default();
        items.push(SkillBrief {
            name,
            description,
            files: count_files(&path),
        });
    }
    items.sort_by(|a, b| a.name.cmp(&b.name));
    items
}

/// 把本地技能目录复制进目标库目录（`dest_dir/<源目录名>/`），返回简介。
/// 源必须是含 `SKILL.md` 的目录；目标同名目录已存在时报错。
pub fn import_skill(src: &Path, dest_dir: &Path) -> anyhow::Result<SkillBrief> {
    anyhow::ensure!(src.is_dir(), "源目录不存在：{}", src.display());
    let name = src
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| anyhow::anyhow!("源目录名不合法：{}", src.display()))?;
    anyhow::ensure!(
        valid_name(name),
        "目录名 {name:?} 不能作为技能名（不要含路径分隔符与 ..，长度不超过 64）"
    );
    let skill_md = src.join("SKILL.md");
    anyhow::ensure!(
        skill_md.is_file(),
        "源目录里没有 SKILL.md：{}",
        src.display()
    );
    let dest = dest_dir.join(name);
    anyhow::ensure!(
        !dest.exists(),
        "全局库已有同名技能：{name}。先删除旧技能再导入"
    );
    std::fs::create_dir_all(dest_dir)?;
    copy_dir(src, &dest)?;
    let content = std::fs::read_to_string(dest.join("SKILL.md")).unwrap_or_default();
    let description = parse_skill_md(&content)
        .map(|meta| meta.description)
        .unwrap_or_default();
    Ok(SkillBrief {
        name: name.to_string(),
        description,
        files: count_files(&dest),
    })
}

/// 递归统计目录内文件数。
fn count_files(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| {
            if entry.path().is_dir() {
                count_files(&entry.path())
            } else {
                1
            }
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    /// 在临时目录里建一个技能目录（SKILL.md + 可选附属文件）。
    fn make_skill(root: &Path, name: &str, description: &str, extra_files: &[&str]) -> PathBuf {
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        let desc_line = if description.is_empty() {
            String::new()
        } else {
            format!("description: {description}\n")
        };
        fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\n{desc_line}---\n\n# {name}\n正文\n"),
        )
        .unwrap();
        for file in extra_files {
            fs::write(dir.join(file), "附属内容\n").unwrap();
        }
        dir
    }

    fn temp_root(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("ai-team-skills-test-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn assignment(name: &str, source: SkillSource, pm: bool, dev: bool) -> SkillAssignment {
        SkillAssignment {
            name: name.to_string(),
            source,
            pm_enabled: pm,
            dev_enabled: dev,
            test_enabled: false,
        }
    }

    // ---------- parse_skill_md ----------

    #[test]
    fn parse_reads_name_and_description_from_frontmatter() {
        let meta = parse_skill_md(
            "---\nname: systematic-debugging\ndescription: 先找根因再修复\n---\n\n# 正文\n",
        );
        assert_eq!(
            meta,
            Some(SkillMeta {
                name: "systematic-debugging".into(),
                description: "先找根因再修复".into(),
            })
        );
    }

    #[test]
    fn parse_tolerates_missing_description_and_crlf() {
        let meta = parse_skill_md("---\r\nname: no-desc\r\n---\r\n\r\n正文\r\n");
        assert_eq!(
            meta,
            Some(SkillMeta {
                name: "no-desc".into(),
                description: String::new(),
            })
        );
    }

    #[test]
    fn parse_returns_none_without_frontmatter() {
        assert_eq!(parse_skill_md("# 普通文档，没有头部\n"), None);
        assert_eq!(parse_skill_md(""), None);
    }

    // ---------- valid_name ----------

    #[test]
    fn name_rejects_empty_traversal_and_separators() {
        for bad in ["", "..", "../x", "a/b", "a\\b", "a..b/../c", "."] {
            assert!(!valid_name(bad), "应拒绝 {bad:?}");
        }
    }

    #[test]
    fn name_accepts_normal_skill_names() {
        for good in [
            "systematic-debugging",
            "test-driven-development",
            "git_workflow",
        ] {
            assert!(valid_name(good), "应接受 {good:?}");
        }
    }

    // ---------- rebuild_workspace ----------

    #[test]
    fn rebuild_copies_enabled_global_skills_and_overwrites_stale() {
        let root = temp_root("copy");
        let global = root.join("global");
        let skills = root.join("ws").join("skills");
        fs::create_dir_all(&skills).unwrap();
        make_skill(&global, "debugging", "先找根因", &[]);
        let assignments = [assignment("debugging", SkillSource::Global, true, false)];

        // 第一次同步：建立副本与清单（清单里有它，才允许覆盖）。
        rebuild_workspace(&skills, &global, &assignments).unwrap();
        // 全局库内容更新后再次同步：副本应被覆盖成新内容。
        make_skill(&global, "debugging", "新描述", &[]);

        let report = rebuild_workspace(&skills, &global, &assignments).unwrap();

        assert_eq!(report.copied, vec!["debugging".to_string()]);
        let copied = fs::read_to_string(skills.join("debugging").join("SKILL.md")).unwrap();
        assert!(copied.contains("新描述"), "副本应是全局库的新内容");
    }

    #[test]
    fn rebuild_copies_attached_files_not_just_skill_md() {
        let root = temp_root("extra-files");
        let global = root.join("global");
        let skills = root.join("ws").join("skills");
        fs::create_dir_all(&skills).unwrap();
        make_skill(&global, "tdd", "先写测试", &["writing-good-tests.md"]);

        rebuild_workspace(
            &skills,
            &global,
            &[assignment("tdd", SkillSource::Global, false, true)],
        )
        .unwrap();

        assert!(
            skills.join("tdd").join("writing-good-tests.md").exists(),
            "附属文件必须随副本一起复制，否则 SKILL.md 的引用会断链"
        );
    }

    #[test]
    fn rebuild_removes_leftover_copy_of_disabled_global_skill() {
        let root = temp_root("remove");
        let global = root.join("global");
        let skills = root.join("ws").join("skills");
        fs::create_dir_all(&skills).unwrap();
        make_skill(&global, "tdd", "先写测试", &[]);
        // 先同步一次留下副本与清单，再取消勾选。
        rebuild_workspace(
            &skills,
            &global,
            &[assignment("tdd", SkillSource::Global, true, false)],
        )
        .unwrap();
        assert!(skills.join("tdd").exists());

        let report = rebuild_workspace(
            &skills,
            &global,
            &[assignment("tdd", SkillSource::Global, false, false)],
        )
        .unwrap();

        assert_eq!(report.removed, vec!["tdd".to_string()]);
        assert!(!skills.join("tdd").exists(), "未启用的全局技能副本应被清理");
    }

    #[test]
    fn rebuild_never_touches_project_skill_directory() {
        let root = temp_root("project");
        let global = root.join("global");
        let skills = root.join("ws").join("skills");
        fs::create_dir_all(&skills).unwrap();
        make_skill(&global, "shared", "全局版", &[]);
        // 项目级技能：未勾选任何角色，但目录必须原样保留
        let project = make_skill(&skills, "git-workflow", "项目专属规范", &["extra.md"]);
        fs::write(project.join("extra.md"), "项目级独有内容").unwrap();

        let report = rebuild_workspace(
            &skills,
            &global,
            &[
                assignment("shared", SkillSource::Global, true, false),
                assignment("git-workflow", SkillSource::Project, false, false),
            ],
        )
        .unwrap();

        assert!(
            project.join("extra.md").exists(),
            "项目级技能目录即使未分配也绝不能被动"
        );
        let untouched = fs::read_to_string(project.join("SKILL.md")).unwrap();
        assert!(untouched.contains("项目专属规范"));
        assert_eq!(report.removed, Vec::<String>::new());
    }

    #[test]
    fn rebuild_skips_global_skill_when_project_skill_has_same_name() {
        let root = temp_root("conflict");
        let global = root.join("global");
        let skills = root.join("ws").join("skills");
        fs::create_dir_all(&skills).unwrap();
        make_skill(&global, "git-workflow", "全局版", &[]);
        let project = make_skill(&skills, "git-workflow", "项目版", &[]);

        let report = rebuild_workspace(
            &skills,
            &global,
            &[
                assignment("git-workflow", SkillSource::Global, true, true),
                assignment("git-workflow", SkillSource::Project, true, true),
            ],
        )
        .unwrap();

        assert_eq!(
            report.skipped_project_conflict,
            vec!["git-workflow".to_string()]
        );
        assert_eq!(report.copied, Vec::<String>::new());
        let kept = fs::read_to_string(project.join("SKILL.md")).unwrap();
        assert!(kept.contains("项目版"), "同名冲突时项目级必须原样保留");
    }

    #[test]
    fn rebuild_leaves_unknown_directories_alone() {
        let root = temp_root("unknown");
        let global = root.join("global");
        let skills = root.join("ws").join("skills");
        fs::create_dir_all(&skills).unwrap();
        // 陌生目录：库中没有登记（用户手工放的未登记内容）
        let stranger = skills.join("hand-made");
        fs::create_dir_all(&stranger).unwrap();
        fs::write(stranger.join("note.txt"), "手工放的").unwrap();

        let report = rebuild_workspace(&skills, &global, &[]).unwrap();

        assert!(stranger.exists(), "未登记的目录不是残留副本，不能删");
        assert_eq!(report.removed, Vec::<String>::new());
    }

    #[test]
    fn rebuild_keeps_project_skill_when_same_name_global_is_disabled() {
        // 回归 D5：同名项目级技能 + 全局未启用时，清理分支不得删除项目级目录。
        let root = temp_root("project-disabled");
        let global = root.join("global");
        let skills = root.join("ws").join("skills");
        fs::create_dir_all(&skills).unwrap();
        make_skill(&global, "git-workflow", "全局版", &[]);
        let project = make_skill(&skills, "git-workflow", "项目版", &[]);

        let report = rebuild_workspace(
            &skills,
            &global,
            &[
                assignment("git-workflow", SkillSource::Global, false, false),
                assignment("git-workflow", SkillSource::Project, false, false),
            ],
        )
        .unwrap();

        assert!(project.exists(), "项目级目录不能被当作全局残留删掉");
        let kept = fs::read_to_string(project.join("SKILL.md")).unwrap();
        assert!(kept.contains("项目版"));
        assert_eq!(report.removed, Vec::<String>::new());
    }

    #[test]
    fn rebuild_cleans_up_copy_after_global_skill_registration_is_gone() {
        // 回归 D3：删除全局技能时登记行一起消失，副本靠清单回收。
        let root = temp_root("deleted");
        let global = root.join("global");
        let skills = root.join("ws").join("skills");
        fs::create_dir_all(&skills).unwrap();
        make_skill(&global, "tdd", "先写测试", &[]);
        rebuild_workspace(
            &skills,
            &global,
            &[assignment("tdd", SkillSource::Global, true, false)],
        )
        .unwrap();
        assert!(skills.join("tdd").exists());

        // 登记行已删（assignments 为空），目录与清单还在。
        let report = rebuild_workspace(&skills, &global, &[]).unwrap();

        assert_eq!(report.removed, vec!["tdd".to_string()]);
        assert!(!skills.join("tdd").exists(), "删除全局技能后副本必须被回收");
    }

    #[test]
    fn rebuild_does_not_overwrite_hand_placed_skill_with_same_name() {
        // 回归 D4 同源隐患：用户手放的同名目录不是框架写的副本，全局启用也不能覆盖。
        let root = temp_root("hand-placed");
        let global = root.join("global");
        let skills = root.join("ws").join("skills");
        fs::create_dir_all(&skills).unwrap();
        make_skill(&global, "git-workflow", "全局版", &[]);
        let hand = make_skill(&skills, "git-workflow", "手放版", &[]);

        let report = rebuild_workspace(
            &skills,
            &global,
            &[assignment("git-workflow", SkillSource::Global, true, true)],
        )
        .unwrap();

        assert_eq!(
            report.skipped_project_conflict,
            vec!["git-workflow".to_string()]
        );
        let kept = fs::read_to_string(hand.join("SKILL.md")).unwrap();
        assert!(kept.contains("手放版"), "手放目录不能被全局副本覆盖");
    }

    // ---------- brief_lines ----------

    #[test]
    fn brief_lines_filter_by_role() {
        let root = temp_root("brief-role");
        let skills = root.join("ws").join("skills");
        fs::create_dir_all(&skills).unwrap();
        make_skill(&skills, "debugging", "先找根因", &[]);
        make_skill(&skills, "tdd", "先写测试", &[]);

        let assignments = [
            assignment("debugging", SkillSource::Global, true, false),
            assignment("tdd", SkillSource::Global, false, true),
        ];

        let pm = brief_lines(&skills, &assignments, Role::Pm);
        assert_eq!(pm.len(), 1, "PM 只看到勾选给 PM 的技能");
        assert!(pm[0].contains("debugging"), "PM 清单应含 debugging：{pm:?}");

        let dev = brief_lines(&skills, &assignments, Role::Dev);
        assert_eq!(dev.len(), 1);
        assert!(dev[0].contains("tdd"));
    }

    #[test]
    fn brief_lines_contain_description_and_absolute_skill_md_path() {
        let root = temp_root("brief-content");
        let skills = root.join("ws").join("skills");
        fs::create_dir_all(&skills).unwrap();
        make_skill(&skills, "tdd", "先写测试再写实现", &[]);

        let lines = brief_lines(
            &skills,
            &[assignment("tdd", SkillSource::Global, true, true)],
            Role::Pm,
        );
        assert_eq!(lines.len(), 1);
        let line = &lines[0];
        assert!(line.contains("tdd"), "应含名字：{line}");
        assert!(line.contains("先写测试再写实现"), "应含简介：{line}");
        let expected = skills.join("tdd").join("SKILL.md");
        assert!(
            line.contains(expected.to_string_lossy().as_ref()),
            "应含 SKILL.md 绝对路径：{line}"
        );
    }

    #[test]
    fn brief_lines_skip_skills_missing_on_disk() {
        let root = temp_root("brief-missing");
        let skills = root.join("ws").join("skills");
        fs::create_dir_all(&skills).unwrap();
        // 登记了、勾选了，但副本还没同步到位（异步同步未完成）
        let assignments = [assignment(
            "not-synced-yet",
            SkillSource::Global,
            true,
            true,
        )];

        let lines = brief_lines(&skills, &assignments, Role::Pm);
        assert!(lines.is_empty(), "磁盘上不存在的技能绝不进清单：{lines:?}");
    }

    #[test]
    fn brief_lines_dedupes_same_name_and_keeps_project_description() {
        // 同名技能同时登记为全局与项目级、都勾给同一角色：
        // 磁盘上只有项目版，清单也必须只有一条，不能出现两行指向同一路径。
        let root = temp_root("brief-dupe");
        let skills = root.join("ws").join("skills");
        fs::create_dir_all(&skills).unwrap();
        make_skill(&skills, "git-workflow", "项目版规范", &[]);

        let assignments = [
            assignment("git-workflow", SkillSource::Global, true, true),
            assignment("git-workflow", SkillSource::Project, true, true),
        ];

        let lines = brief_lines(&skills, &assignments, Role::Pm);
        assert_eq!(lines.len(), 1, "同名技能在清单里只能出现一条：{lines:?}");
        assert!(lines[0].contains("项目版规范"));
    }

    #[test]
    fn brief_lines_empty_when_no_assignment() {
        let root = temp_root("brief-empty");
        let skills = root.join("ws").join("skills");
        fs::create_dir_all(&skills).unwrap();
        make_skill(&skills, "debugging", "先找根因", &[]);

        let lines = brief_lines(&skills, &[], Role::Pm);
        assert!(lines.is_empty());
    }

    // ---------- scan_skills / import_skill ----------

    #[test]
    fn scan_skills_lists_sorted_with_description_and_file_count() {
        let root = temp_root("scan");
        make_skill(&root, "tdd", "先写测试", &["writing-good-tests.md"]);
        make_skill(&root, "debugging", "先找根因", &[]);
        // 非 skill 目录（没有 SKILL.md）与散文件不进清单
        fs::create_dir_all(root.join("not-a-skill")).unwrap();
        fs::write(root.join("loose.txt"), "散文件").unwrap();

        let items = scan_skills(&root);
        let names: Vec<&str> = items.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["debugging", "tdd"],
            "按名字排序且跳过非技能目录"
        );
        assert_eq!(items[0].description, "先找根因");
        assert_eq!(items[1].files, 2, "SKILL.md + 附属文件");
        assert!(scan_skills(&root.join("not-a-skill")).is_empty());
        assert!(scan_skills(&root.join("不存在的目录")).is_empty());
    }

    #[test]
    fn import_skill_copies_directory_and_rejects_bad_sources() {
        let root = temp_root("import");
        let src = make_skill(&root.join("src"), "tdd", "先写测试", &["guide.md"]);
        let global = root.join("global");

        let brief = import_skill(&src, &global).unwrap();
        assert_eq!(brief.name, "tdd");
        assert_eq!(brief.description, "先写测试");
        assert_eq!(brief.files, 2);
        assert!(global.join("tdd").join("guide.md").exists());

        // 同名已存在 → 拒绝
        assert!(import_skill(&src, &global).is_err());
        // 没有 SKILL.md 的目录 → 拒绝
        let plain = root.join("src").join("plain");
        fs::create_dir_all(&plain).unwrap();
        assert!(import_skill(&plain, &global).is_err());
        // 非法目录名 → 拒绝
        let bad = root.join("src").join("bad name");
        fs::create_dir_all(&bad).unwrap();
        fs::write(bad.join("SKILL.md"), "---\nname: bad\n---\n").unwrap();
        assert!(import_skill(&bad, &global).is_err());
    }
}
