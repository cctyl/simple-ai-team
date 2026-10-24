//! 状态机主循环：文档 -> 开发 -> 检查 -> 打回修复 -> 交付。

use crate::agent::codebuddy::DevSession;
use crate::agent::{self, AgentInvocation, AgentKind, AgentRunResult};
use crate::config::{
    DEFAULT_DEV_TIMEOUT_MINUTES, DEFAULT_PM_TIMEOUT_MINUTES, LoadedConfig,
};
use crate::protocol::{self, CheckVerdict};
use crate::prompts;
use crate::state::{StageStatus, TaskState, timestamp};
use crate::timeline::Reporter;
use crate::workspace::TaskWorkspace;
use anyhow::{Context, Result, bail};
use std::path::Path;
use std::sync::Arc;

/// 一条命令跑完的入口。
pub async fn run(
    loaded: &LoadedConfig,
    workspace_root: &Path,
    requirement: String,
    title: Option<String>,
    max_reject: Option<u32>,
    simulate_reject: u32,
) -> Result<TaskState> {
    let requirement = requirement.trim().to_string();
    if requirement.is_empty() {
        bail!("需求内容为空。请用 --requirement / --requirement-file 传入，或直接从标准输入粘贴需求。");
    }

    let title = title
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| protocol::first_meaningful_line(&requirement, 40));

    let ws = TaskWorkspace::create(workspace_root, Some(&title))?;
    let reporter = Reporter::new(&ws.logs_dir())?;

    reporter.stage(&format!("任务 {} 开始", ws.task_id));
    if !loaded.existed {
        reporter.warn(&format!(
            "配置文件不存在（{}），本次使用内置默认值",
            loaded.path.display()
        ));
    }
    reporter.info(&format!("标题：{title}"));
    reporter.info(&format!("任务目录：{}", ws.root.display()));
    reporter.info(&format!(
        "模型：PM={}，开发={}；打回上限={}",
        model_label(loaded.config.pm.model.as_deref()),
        model_label(loaded.config.dev.model.as_deref()),
        max_reject.unwrap_or(loaded.config.max_reject_count)
    ));

    let mut state = TaskState::new(
        &ws.task_id,
        &title,
        max_reject.unwrap_or(loaded.config.max_reject_count),
    );
    let input_path = ws.write_input(&title, &requirement)?;
    state.artifacts.input_requirement = Some(input_path.display().to_string());
    state.simulate_reject_left = simulate_reject;
    state.save(&ws.state_path())?;
    reporter.info("原始需求已落盘：input/REQUIREMENT.md");
    if simulate_reject > 0 {
        reporter.warn(&format!(
            "调试开关生效：前 {simulate_reject} 次检查会被强制判为 FAIL（用于验证打回修复链路）"
        ));
    }

    let mut ctx = Ctx {
        cfg: loaded,
        ws,
        state,
        reporter,
    };

    ctx.docs_phase().await?;
    if ctx.state.status == StageStatus::Paused {
        return Ok(ctx.finish_paused());
    }

    if !ctx.dev_phase().await? {
        return Ok(ctx.finish_paused());
    }

    ctx.review_phase().await?;
    if ctx.state.status == StageStatus::Paused {
        return Ok(ctx.finish_paused());
    }

    if ctx.state.status == StageStatus::Delivered {
        // 交付摘要是辅助产物，写失败不应把已交付的任务报成错误。
        if let Err(err) = ctx.deliver() {
            ctx.reporter
                .warn(&format!("写交付摘要失败（不影响交付判定）：{err:#}"));
        }
    }

    Ok(ctx.state)
}

fn model_label(model: Option<&str>) -> &str {
    model.map(str::trim).filter(|m| !m.is_empty()).unwrap_or("CLI 默认")
}

/// 调试用：在检查报告末尾追加一个明确标注的模拟打回项，并让结论变成 FAIL。
fn append_simulated_reject(path: &Path, round: u32) -> Result<()> {
    let note = format!(
        "\n\n---\n\n## 调度器模拟打回项（测试用，非 PM 判定）\n\n\
         - SIM-{round}：请在 `code/` 下新增 `FIX-VERIFY.md`，内容包含一行 `fix-ok`，\
         用于验证「打回 → 续聊修复 → 再次检查」链路。\n\n\
         CHECK: FAIL\n"
    );
    if path.is_file() {
        let existing = std::fs::read_to_string(path).unwrap_or_default();
        let sanitized = existing.replace("CHECK: PASS", "CHECK: PASS（已被调度器模拟打回覆盖）");
        std::fs::write(path, format!("{sanitized}{note}"))?;
    } else {
        std::fs::write(path, format!("# 第 {round} 次检查报告\n{note}"))?;
    }
    Ok(())
}

struct Ctx<'a> {
    cfg: &'a LoadedConfig,
    ws: TaskWorkspace,
    state: TaskState,
    reporter: Arc<Reporter>,
}

impl<'a> Ctx<'a> {
    fn save(&self) -> Result<()> {
        self.state.save(&self.ws.state_path())
    }

    fn set_status(&mut self, to: StageStatus, reason: &str) -> Result<()> {
        let from = self.state.status;
        self.state.transition(to, reason);
        self.save()?;
        if from != to {
            self.reporter
                .info(&format!("状态：{} → {}", from.label(), to.label()));
        }
        Ok(())
    }

    fn pause(&mut self, reason: String) -> Result<()> {
        self.reporter.error(&reason);
        self.state.pause(reason);
        self.save()?;
        Ok(())
    }

    fn finish_paused(&self) -> TaskState {
        self.state.clone()
    }

    async fn run_pm(&self, stage: &str, prompt: String) -> Result<AgentRunResult> {
        let plan = agent::pi::plan(&self.cfg.config.pm, &self.state.pm_session_id)?;
        let invocation = AgentInvocation {
            kind: AgentKind::Pm,
            stage: stage.to_string(),
            prompt,
            cwd: self.ws.root.clone(),
            log_dir: self.ws.logs_dir(),
            timeout_minutes: self
                .cfg
                .config
                .pm
                .timeout_minutes(DEFAULT_PM_TIMEOUT_MINUTES),
        };
        agent::run(invocation, plan, &self.reporter).await
    }

    async fn run_dev(
        &self,
        stage: &str,
        prompt: String,
        session: DevSession<'_>,
    ) -> Result<AgentRunResult> {
        let plan = agent::codebuddy::plan(&self.cfg.config.dev, session)?;
        let invocation = AgentInvocation {
            kind: AgentKind::Dev,
            stage: stage.to_string(),
            prompt,
            cwd: self.ws.root.clone(),
            log_dir: self.ws.logs_dir(),
            timeout_minutes: self
                .cfg
                .config
                .dev
                .timeout_minutes(DEFAULT_DEV_TIMEOUT_MINUTES),
        };
        agent::run(invocation, plan, &self.reporter).await
    }

    /// 阶段一：PM 产出三份文档；文件即事实，校验不过就让 PM 重写。
    async fn docs_phase(&mut self) -> Result<()> {
        self.set_status(StageStatus::DocsGenerating, "开始产出需求文档")?;
        let retries = self.cfg.config.artifact_retry;
        let mut last_reason = String::from("未知原因");
        let mut last_pm_error: Option<String> = None;

        for attempt in 1..=retries + 1 {
            self.reporter.stage(&format!("阶段 1/4：PM 产出文档（第 {attempt} 次）"));
            let mut prompt = prompts::render(
                prompts::PM_DOCS,
                &[("TASK_DIR", &self.ws.display_root())],
            );
            if attempt > 1 {
                prompt.push_str(&format!(
                    "\n\n# 重试提示\n\n上一轮调度器校验未通过：{last_reason}。\n请把缺失或不合格的文件重新写完整（覆盖旧文件），确保 ACCEPTANCE.md 每条都是 `- AC-<编号>：` 格式。\n"
                ));
            }

            match self.run_pm(&format!("docs-{attempt}"), prompt).await {
                Ok(result) => {
                    if let Some(err) = &result.error {
                        self.reporter.warn(err);
                        last_pm_error = Some(err.clone());
                    }
                    self.reporter.info(&format!(
                        "PM 用时 {:.0} 秒，事件 {} 条",
                        result.duration.as_secs_f64(),
                        result.event_count
                    ));
                    if !result.final_text.trim().is_empty() {
                        self.reporter.info(&format!(
                            "PM 收尾：{}",
                            protocol::one_line(&result.final_text, 200)
                        ));
                    }
                    if !protocol::has_marker(&result.final_text, "DOCS: DONE") {
                        self.reporter
                            .warn("PM 未输出 `DOCS: DONE` 标记（不阻断，以文件校验为准）");
                    }
                }
                Err(err) => {
                    self.pause(format!("调用 PM 失败：{err:#}"))?;
                    return Ok(());
                }
            }

            let validation = self.ws.validate_docs();
            if validation.ok {
                self.reporter.info(&validation.describe());
                self.state.artifacts.requirement_doc =
                    Some(self.ws.requirement_doc().display().to_string());
                self.state.artifacts.acceptance_doc =
                    Some(self.ws.acceptance_doc().display().to_string());
                self.state.artifacts.handoff_doc =
                    Some(self.ws.handoff_doc().display().to_string());
                self.set_status(StageStatus::DocsReady, "三份文档齐备（第一期自动确认）")?;
                self.reporter.info("文档已自动确认，进入开发环节");
                return Ok(());
            }

            last_reason = validation.describe();
            self.reporter.warn(&format!("文档校验未通过：{last_reason}"));
            if attempt > retries {
                break;
            }
            self.reporter.info("向 PM 补发一次更明确的指令");
        }

        let error_hint = last_pm_error
            .map(|err| format!("；最后一次 PM 报错：{err}"))
            .unwrap_or_default();
        self.pause(format!(
            "文档产出失败（已重试 {retries} 次）：{last_reason}{error_hint}"
        ))?;
        Ok(())
    }

    /// 阶段二：开发首次实现。
    async fn dev_phase(&mut self) -> Result<bool> {
        self.set_status(StageStatus::DevRunning, "开始首次实现")?;
        self.reporter.stage("阶段 2/4：开发首次实现");

        let prompt =
            prompts::render(prompts::DEV_IMPLEMENT, &[("TASK_DIR", &self.ws.display_root())]);
        let result = match self
            .run_dev("dev-1", prompt, DevSession::New)
            .await
        {
            Ok(result) => result,
            Err(err) => {
                self.pause(format!("调用开发失败：{err:#}"))?;
                return Ok(false);
            }
        };

        if let Some(id) = &result.session_id {
            self.state.dev_session_id = Some(id.clone());
            self.reporter.info(&format!("开发会话 ID 已记录：{id}"));
        } else {
            self.reporter
                .warn("未解析到开发会话 ID，打回修复将退回 --continue 续聊");
        }
        self.reporter.info(&format!(
            "开发用时 {:.0} 秒，事件 {} 条",
            result.duration.as_secs_f64(),
            result.event_count
        ));
        if let Some(err) = &result.error {
            self.pause(format!("开发执行失败：{}（{err}）", result.describe_failure()))?;
            return Ok(false);
        }

        if !crate::workspace::file_is_non_empty(&self.ws.dev_report(), 50) {
            self.pause(format!(
                "开发未产出 report/REPORT.md，无法判定完成；事件流：{}",
                result.stdout_log.display()
            ))?;
            return Ok(false);
        }

        if !protocol::has_marker(&result.final_text, "DEV: DONE") {
            self.reporter
                .warn("开发未输出 `DEV: DONE` 标记（不阻断，以 REPORT.md 为准）");
        }

        self.state.artifacts.dev_report = Some(self.ws.dev_report().display().to_string());
        self.state.artifacts.code_dir = Some(self.ws.code_dir().display().to_string());
        self.save()?;
        self.reporter.info("开发完成报告已产出：report/REPORT.md");
        Ok(true)
    }

    /// 阶段三/四：PM 检查，失败则打回开发续聊修复，直到通过或超限。
    async fn review_phase(&mut self) -> Result<()> {
        loop {
            let round = self.state.reject_count + 1;
            self.set_status(
                StageStatus::Reviewing,
                &format!("第 {round} 次检查"),
            )?;
            self.reporter
                .stage(&format!("阶段 3/4：PM 检查（第 {round} 次）"));

            let review_path = self.ws.review_path(round);
            // 清理同名残留，避免把上一轮的结论误判成本轮结果。
            let _ = std::fs::remove_file(&review_path);

            let prompt = prompts::render(
                prompts::PM_REVIEW,
                &[
                    ("TASK_DIR", &self.ws.display_root()),
                    ("REVIEW_NO", &round.to_string()),
                ],
            );

            let mut result = match self
                .run_pm(&format!("review-{round}"), prompt)
                .await
            {
                Ok(result) => result,
                Err(err) => {
                    self.pause(format!("调用 PM 检查失败：{err:#}"))?;
                    return Ok(());
                }
            };
            if let Some(err) = &result.error {
                self.reporter.warn(err);
            }
            self.reporter.info(&format!(
                "PM 检查用时 {:.0} 秒，事件 {} 条",
                result.duration.as_secs_f64(),
                result.event_count
            ));

            let mut verdict = protocol::verdict_from_file(&review_path)
                .or_else(|| protocol::parse_check_verdict(&result.final_text));

            if verdict.is_none() {
                // 模型调用本身失败（如连不上模型服务）时，再补发一次也只会白跑，
                // 直接暂停并把真实原因报出来。
                if let Some(err) = &result.error {
                    self.pause(format!(
                        "PM 检查调用失败，未产出检查结论：{}（{err}）",
                        result.describe_failure()
                    ))?;
                    return Ok(());
                }
                self.reporter
                    .warn("未解析到 CHECK 结论行，向 PM 补发一次结论格式指令");
                let recheck_prompt = prompts::render(
                    prompts::PM_RECHECK,
                    &[
                        ("TASK_DIR", &self.ws.display_root()),
                        ("REVIEW_FILE", &format!("report/REVIEW-{round}.md")),
                    ],
                );
                match self
                    .run_pm(&format!("review-{round}-recheck"), recheck_prompt)
                    .await
                {
                    Ok(recheck) => {
                        if let Some(err) = &recheck.error {
                            self.reporter.warn(err);
                        }
                        result = recheck;
                        verdict = protocol::verdict_from_file(&review_path)
                            .or_else(|| protocol::parse_check_verdict(&result.final_text));
                    }
                    Err(err) => {
                        self.pause(format!("补发检查结论失败：{err:#}"))?;
                        return Ok(());
                    }
                }
            }

            let Some(mut verdict) = verdict else {
                let detail = result
                    .error
                    .as_deref()
                    .unwrap_or("模型没有输出 CHECK 结论行");
                self.pause(format!(
                    "PM 检查没有给出 CHECK: PASS / CHECK: FAIL 结论，无法自动判定（{detail}）"
                ))?;
                return Ok(());
            };

            // 调试开关：把 PASS 强制改成 FAIL，用于验证打回修复链路。
            if verdict == CheckVerdict::Pass && self.state.simulate_reject_left > 0 {
                self.state.simulate_reject_left -= 1;
                append_simulated_reject(&review_path, round)
                    .with_context(|| "写入模拟打回项失败")?;
                self.reporter.warn(
                    "调试开关生效：本轮 PM 判定为 PASS，被调度器模拟改成 FAIL（见检查报告末尾）",
                );
                verdict = CheckVerdict::Fail;
            }

            self.reporter
                .info(&format!("PM 检查结论：{}", verdict.label()));

            if review_path.is_file() {
                self.state
                    .artifacts
                    .reviews
                    .push(review_path.display().to_string());
                self.reporter
                    .info(&format!("检查报告：report/REVIEW-{round}.md"));
            } else {
                self.reporter
                    .warn("PM 没有写检查报告文件，仅有口头结论");
            }

            if verdict == CheckVerdict::Pass {
                self.set_status(StageStatus::Delivered, "检查通过，交付完成")?;
                self.save()?;
                return Ok(());
            }

            // 不通过 -> 打回
            self.state.reject_count += 1;
            if self.state.reject_count > self.state.max_reject_count {
                self.pause(format!(
                    "打回次数已达上限（{} 次），需要人工介入仲裁",
                    self.state.max_reject_count
                ))?;
                return Ok(());
            }

            let round = self.state.reject_count;
            self.set_status(
                StageStatus::DevFixing,
                &format!("第 {round} 次打回修复"),
            )?;
            self.reporter
                .stage(&format!("阶段 4/4：开发修复（第 {round} 次打回）"));

            let fix_prompt = prompts::render(
                prompts::DEV_FIX,
                &[
                    ("TASK_DIR", &self.ws.display_root()),
                    ("REJECT_COUNT", &round.to_string()),
                    ("REVIEW_FILE", &format!("report/REVIEW-{round}.md")),
                ],
            );

            let session = match self.state.dev_session_id.as_deref() {
                Some(id) => DevSession::Resume(id),
                None => DevSession::ContinueLatest,
            };
            let fix_result = match self
                .run_dev(&format!("fix-{round}"), fix_prompt, session)
                .await
            {
                Ok(result) => result,
                Err(err) => {
                    self.pause(format!("调用开发修复失败：{err:#}"))?;
                    return Ok(());
                }
            };

            if let Some(id) = &fix_result.session_id {
                self.state.dev_session_id = Some(id.clone());
            }
            if let Some(err) = &fix_result.error {
                self.pause(format!(
                    "开发修复执行失败：{}（{err}）",
                    fix_result.describe_failure()
                ))?;
                return Ok(());
            }
            if !crate::workspace::file_is_non_empty(&self.ws.dev_report(), 50) {
                self.pause(format!(
                    "开发修复后未更新 report/REPORT.md；事件流：{}",
                    fix_result.stdout_log.display()
                ))?;
                return Ok(());
            }

            self.reporter.info(&format!(
                "开发修复完成，用时 {:.0} 秒；重新提交检查",
                fix_result.duration.as_secs_f64()
            ));
            self.save()?;
        }
    }

    /// 检查通过：调度器自己写交付摘要（不交给 AI）。
    fn deliver(&mut self) -> Result<()> {
        let code = self.ws.code_summary();
        let review_list = if self.state.artifacts.reviews.is_empty() {
            "（无）".to_string()
        } else {
            self.state
                .artifacts
                .reviews
                .iter()
                .map(|p| {
                    Path::new(p)
                        .file_name()
                        .map(|n| format!("report/{}", n.to_string_lossy()))
                        .unwrap_or_else(|| p.clone())
                })
                .collect::<Vec<_>>()
                .join("、")
        };

        let content = format!(
            "# 交付摘要\n\n\
             - 任务：{}（{}）\n\
             - 任务目录：`{}`\n\
             - 检查结论：通过\n\
             - 打回次数：{}\n\
             - 完成时间：{}\n\n\
             ## 产物\n\n\
             - 需求文档：`docs/REQUIREMENT.md`\n\
             - 验收标准：`docs/ACCEPTANCE.md`\n\
             - 交接说明：`docs/HANDOFF.md`\n\
             - 代码目录：`code/`（{} 个文件，{:.1} KB）\n\
             - 开发报告：`report/REPORT.md`\n\
             - 检查报告：{}\n\
             - 时间线：`logs/timeline.md`\n\
             - 原始事件流：`logs/*.jsonl`\n\n\
             ## 如何验收\n\n\
             1. 打开 `docs/ACCEPTANCE.md`，逐条对照。\n\
             2. 在 `code/` 目录按 `report/REPORT.md` 的「如何运行」启动，实际点一遍。\n\
             3. 若不满意，可把意见作为新的需求重新发起任务；后续版本会支持 Web 验收界面。\n\n\
             ## 代码文件示例\n\n{}\n",
            self.state.title,
            self.state.task_id,
            self.ws.root.display(),
            self.state.reject_count,
            timestamp(),
            code.files,
            code.bytes as f64 / 1024.0,
            review_list,
            if code.sample.is_empty() {
                "（code/ 目录没有文件）".to_string()
            } else {
                code.sample
                    .iter()
                    .map(|name| format!("- `code/{name}`"))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        );

        std::fs::write(self.ws.delivery_path(), content)
            .with_context(|| "写入 report/DELIVERY.md 失败")?;
        self.state.artifacts.delivery = Some(self.ws.delivery_path().display().to_string());
        self.state.artifacts.code_dir = Some(self.ws.code_dir().display().to_string());
        self.save()?;

        self.reporter.stage("交付完成");
        self.reporter.info(&format!("任务：{}（{}）", self.state.task_id, self.state.title));
        self.reporter.info(&format!("任务目录：{}", self.ws.root.display()));
        self.reporter.info(&format!(
            "代码：code/（{} 个文件，{:.1} KB）；打回 {} 次",
            code.files,
            code.bytes as f64 / 1024.0,
            self.state.reject_count
        ));
        self.reporter.info(&format!("检查报告：{review_list}"));
        self.reporter.info("交付摘要：report/DELIVERY.md");
        self.reporter.info("时间线：logs/timeline.md");
        self.reporter
            .info("请按 docs/ACCEPTANCE.md 逐条验收（第一期不做界面，直接看文件与代码）");
        Ok(())
    }
}
