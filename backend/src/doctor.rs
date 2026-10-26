//! 环境自检：不消耗模型额度，只验证命令能否启动、目录能否写。

use crate::agent::{AgentKind, command};
use crate::config::{AgentConfig, CliKind, LoadedConfig};
use crate::timeline::Reporter;
use anyhow::Result;
use std::path::Path;

pub async fn run(loaded: &LoadedConfig, workspace_root: &Path) -> Result<bool> {
    let reporter = Reporter::console_only();
    reporter.stage("环境自检");
    reporter.info(&format!("配置文件：{}", loaded.path.display()));
    if !loaded.existed {
        reporter.warn("配置文件不存在，当前使用内置默认值（不会自动创建文件）");
    }
    reporter.info(&format!("设置库：{}", loaded.store.path().display()));
    reporter.info(&format!("工作区目录：{}", workspace_root.display()));
    reporter.info(&format!(
        "打回上限：{} 次；产物补齐重试：{} 次",
        loaded.config.max_reject_count, loaded.config.artifact_retry
    ));

    let mut all_ok = true;

    let agents = [
        (
            AgentKind::Pm,
            loaded.config.pm.cli_kind(CliKind::Pi),
            "PM",
            &loaded.config.pm,
        ),
        (
            AgentKind::Dev,
            loaded.config.dev.cli_kind(CliKind::Codebuddy),
            "开发",
            &loaded.config.dev,
        ),
    ];

    for (kind, cli, role, cfg) in agents {
        let name = format!("{role}（{}）", cli.label());
        all_ok &= check_agent(&reporter, kind, cli, &name, cfg).await;
    }

    reporter.stage("工作区检查");
    match std::fs::create_dir_all(workspace_root) {
        Ok(()) => {
            let probe = workspace_root.join(".ai-team-write-test");
            match std::fs::write(&probe, b"ok") {
                Ok(()) => {
                    let _ = std::fs::remove_file(&probe);
                    reporter.info("工作区可写");
                }
                Err(err) => {
                    reporter.error(&format!("工作区不可写：{err}"));
                    all_ok = false;
                }
            }
        }
        Err(err) => {
            reporter.error(&format!("无法创建工作区目录：{err}"));
            all_ok = false;
        }
    }

    reporter.stage("自检结论");
    if all_ok {
        reporter.info("通过。可以执行：ai-team run --requirement \"你的需求\"");
    } else {
        reporter.error("发现问题，请按上面的提示处理后重试");
    }

    Ok(all_ok)
}

async fn check_agent(
    reporter: &Reporter,
    kind: AgentKind,
    cli: CliKind,
    name: &str,
    cfg: &AgentConfig,
) -> bool {
    reporter.stage(&format!("{name}"));
    reporter.info(&format!(
        "模型：{}",
        cfg.model
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .unwrap_or("未配置（使用 CLI 默认模型）")
    ));
    reporter.info(&format!(
        "单次超时：{} 分钟",
        cfg.timeout_minutes(match kind {
            AgentKind::Pm => crate::config::DEFAULT_PM_TIMEOUT_MINUTES,
            AgentKind::Dev => crate::config::DEFAULT_DEV_TIMEOUT_MINUTES,
        })
    ));

    let resolved = match command::resolve(cfg, cli) {
        Ok(resolved) => resolved,
        Err(err) => {
            reporter.error(&format!("{name} 不可用：{err}"));
            return false;
        }
    };

    reporter.info(&format!("启动命令：{}", resolved.display()));
    if resolved.via_fallback {
        reporter.warn("该命令不在 PATH 中，已通过 npm 全局目录回退找到（不影响使用）");
    }
    if resolved.needs_cmd_shell {
        reporter.warn("该命令将通过 cmd /C 启动");
    }

    match command::probe_version(&resolved, &[]).await {
        Ok(version) => {
            reporter.info(&format!("可执行，版本输出：{version}"));
            true
        }
        Err(err) => {
            reporter.error(&format!("启动失败：{err:#}"));
            false
        }
    }
}
