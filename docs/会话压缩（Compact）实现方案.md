# 会话压缩（手动 Compact）实现方案

> 目标：在会话界面提供一个「压缩这个会话」按钮，用户点一下就能把 PM / 开发会话的历史上下文压缩成摘要，而不改变调度器现有的「一次性进程」主链路。
> 结构原则：**两个 CLI 各走各的路，不强行统一**——pi 必须借一次短命 RPC 进程；codebuddy 直接 `-p "/compact"` 就行。
> 状态：设计稿，pi 路径已代码核实，codebuddy 路径已本机实测（v2.177.1）。
> 关联文档：[Pi CLI 无头模式与会话恢复指南](./Pi-CLI-无头模式与会话恢复指南.md)、[CodeBuddy CLI 无头模式与会话恢复指南](./CodeBuddy-CLI-无头模式与会话恢复指南.md)。

---

## 0. 结论速览

| | pi | codebuddy |
|---|---|---|
| 手动压缩入口 | 仅 RPC：`{"type":"compact"}` | `-p … "/compact"`（位置参数或 stdin 均可） |
| 是否需要长驻/额外进程 | 需要一次短命 RPC 进程 | **不需要**，复用现有一次性调用 |
| 参数构造 | 新增 `pi::rpc_plan` | 新增 `codebuddy::compact_plan` |
| 执行 | 新增 `agent/rpc.rs` 最小 JSONL 客户端 | 直接复用 `agent::run` |
| 自定义指令 | `{"type":"compact","customInstructions":"…"}` | `/compact <指令>` |
| 成功判据 | response `success:true`，带 tokens | `result` 记录 `subtype:"success"` |
| 结果产物 | `tokensBefore / estimatedTokensAfter` | 摘要正文（`<conversation_history_summary>`） |
| 压缩落盘 | 会话文件新增 `type:"compaction"` 条目 | 会话文件新增 `isSummary/isCompacted` 记录（已实测） |

一句话：`agent/compact.rs` 做编排 + 按 CLI 分派，`pi` 分支走 RPC，`codebuddy` 分支走现成的 `agent::run`。

---

## 1. 要解决的问题

当前调度器对 agent 的每一次调用都是一次性进程，逐阶段累积到同一个会话里：

- `Chatting` 阶段多轮聊天、`DevRunning → Reviewing(FAIL) → DevFixing` 反复打回，上下文会越来越大；
- 两家都有自动压缩，但触发时机不可控，用户没有「我现在就想压一下」的手段；
- `/compact` 在 pi 里是**交互式 TUI 专属**斜杠命令，无头调用发不进去；
- codebuddy 的 `/compact` 恰好相反——**无头模式也认**，只是文档没有明写。

所以需要一个由 UI 主动触发的压缩入口，并按 CLI 分成两条实现。

---

## 2. 总体设计

```
UI ──POST /api/tasks/{id}/compact──► AppState（判 CLI、加锁）
                                        │
                     ┌──────────────────┴──────────────────┐
              cli == pi                             cli == codebuddy
                     │                                     │
   spawn "pi --mode rpc --session-id X"        agent::run(一次性进程)
   stdin: {"id":"c1","type":"compact"}          prompt(stdin): "/compact [指令]"
   stdout: {"type":"response",…,"data":{…}}     args: -p --output-format stream-json --resume X
   stdin EOF → 退出                             进程自然结束
                     │                                     │
                     └──────────► Reporter + SSE ◄─────────┘
```

两者共同的硬约束（分开实现，但规则一样）：

1. **只能在空窗期压缩**：压缩会打断正在跑的 run，且两个进程并发写同一个会话文件会损坏数据 → 用 `app.locks` + `app.chat_locks` 双锁。
2. **cwd 必须与角色一致**：两家的会话都存在「按工作目录分组」的目录里。
   - PM 的 cwd = `ws.root`（会话元数据目录）
   - 开发的 cwd = `ws.code_dir()`（用户真实项目目录）
3. **压缩一次 = 一次额外 LLM 调用**（摘要），要计入成本预期。

---

## 3. pi 路径

### 3.1 为什么不能直接发 `/compact`

pi 本地实现（`@earendil-works/pi-coding-agent@1.4.0`）可确认：

- `dist/modes/print-mode.js` 的 `runPrintMode()` 只把 messages 依次喂给 `session.prompt()`，不读 stdin 命令；
- `dist/core/agent-session.js` 的 `prompt()` 只拦截**扩展自定义**的 `/xxx`（`_tryExecuteExtensionCommand`），内置 `/compact` 不在此列；
- 只有 `dist/modes/rpc/rpc-mode.js` 有命令分发：

```417:426:dist/modes/rpc/rpc-mode.js
            // =================================================================
            // Compaction
            // =================================================================
            case "compact": {
                const result = await session.compact(command.customInstructions);
                return success(id, "compact", result);
            }
            case "set_auto_compaction": {
                session.setAutoCompactionEnabled(command.enabled);
                return success(id, "set_auto_compaction");
            }
```

`AgentSession.compact()` 的注释写明它是「the manual entry point used by `/compact`, RPC, and extensions」。

### 3.2 四个 pi 专属的坑

**① stdin 不能写完就关。** `rpc-mode.js` 里 `process.stdin.on("end", …→ shutdown() → process.exit())`，而 `handleInputLine` 是异步的：

- ❌ `echo '{"type":"compact"}' | pi --mode rpc …`（EOF 抢跑，压缩被截断）
- ✅ 写命令行 → 保持 stdin 打开 → 读到 response → 再 `drop(stdin)`

**② `compact()` 会先 `await this.abort()`。** 有进程在跑就会被硬打断，所以必须先拿双锁。

**③ `--session-id` 是「有则开、无则建」。** 对从没聊过的会话压缩会留下空会话文件。用 `ws.chat_path().is_file()`（`TaskDto.has_chat` 即此来源，`server.rs:451`）或 `dev_session_id` 非空来前置拦截。

**④ 必须透传模型，且不能传空串。** 摘要是额外的模型调用；`pi --model ""` 会报错，参考 `orchestrator.rs::agent_cfg` 的 `.filter(|m| !m.trim().is_empty())`。

### 3.3 新增 `backend/src/agent/rpc.rs`

只做一件事：启动 RPC 进程、发一条命令、等 response、优雅退出。

```rust
pub struct RpcReply {
    pub success: bool,
    pub data: Option<serde_json::Value>,
    pub error: Option<String>,
}

pub async fn request(
    plan: &AgentCommandPlan,
    cwd: &Path,
    command: serde_json::Value,
    timeout: Duration,
    logs_dir: &Path,
    stage: &str,
) -> Result<RpcReply> {
    let mut cmd = command::build_command(&plan.resolved, &plan.args);
    cmd.current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn()?;

    // ① 写命令行，但不关闭 stdin（坑①）
    let mut stdin = child.stdin.take().context("获取 stdin 失败")?;
    let mut line = serde_json::to_vec(&command)?;
    line.push(b'\n');
    stdin.write_all(&line).await?;
    stdin.flush().await?;

    // ② stderr 单独落盘（RPC 的日志全在这里）
    tokio::spawn(drain_stderr(
        child.stderr.take(),
        logs_dir.join(format!("{stage}.stderr.log")),
    ));

    // ③ 读到匹配 id 的 response 为止
    let reply = match tokio::time::timeout(
        timeout,
        read_reply(child.stdout.take()?, "c1", logs_dir, stage),
    )
    .await
    {
        Ok(result) => result?,
        Err(_) => {
            // 超时必须杀进程树，kill_on_drop 管不到 node 的子进程
            if let Some(pid) = child.id() {
                kill_tree(pid).await;
            }
            bail!("压缩超时（{} 秒）", timeout.as_secs());
        }
    };

    // ④ 收到结果后再关 stdin → EOF → 进程正常退出（坑①）
    drop(stdin);
    let _ = tokio::time::timeout(Duration::from_secs(20), child.wait()).await;
    Ok(reply)
}
```

`read_reply` 要点：

- 逐行读，非法 JSON 行跳过并原样写进 `logs/<stage>.jsonl`（与 `parse_stdout` 同款容错）；
- 只认 `type == "response"` 且 `id == "c1"` 的行；
- RPC **不会**像 json 模式那样先输出 session header（`rpc-mode.js` 无 `getHeader`），第一行就可能是 response；
- 途中的 `compaction_start` / `compaction_end` 事件可顺手翻译成时间线文案。

### 3.4 `pi.rs` 增加 `rpc_plan`

```rust
/// `pi --mode rpc --session-id <id> [--model <m>]`：只用于发 compact 命令。
pub fn rpc_plan(cfg: &AgentConfig, session_id: &str) -> Result<AgentCommandPlan> {
    let resolved = command::resolve(cfg, cfg.cli_kind(CliKind::Pi))?;
    let mut args = vec!["--mode".to_string(), "rpc".to_string()];
    let id = session_id.trim();
    if !id.is_empty() {
        args.push("--session-id".to_string());
        args.push(id.to_string());
    }
    if let Some(model) = cfg.model.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
        args.push("--model".to_string());
        args.push(model.to_string());
    }
    args.extend(cfg.extra_args.iter().cloned());
    Ok(AgentCommandPlan { resolved, args })
}
```

---

## 4. codebuddy 路径

### 4.1 实测结论（本机 v2.177.1）

```bash
# ① 直接给命令：被识别为压缩，不是普通提问
codebuddy -p "/compact" --no-session-persistence --output-format json
#   → stdout 首条 user 消息是压缩系统提示词（"create a detailed summary of the conversation so far"）

# ② 压缩指定会话并落盘
codebuddy -p "只回复两个字：好的" --output-format json            # → session 01a1b532-…
codebuddy -p --resume 01a1b532-… "/compact" --output-format stream-json
#   → 会话文件 ~/.codebuddy/projects/c-Users-tyl-…/01a1b532-….jsonl
#     出现 isSummary / isCompacted 与 <conversation_history_summary> 记录

# ③ stdin 形式同样被识别（这意味着可以复用现有 agent::run）
"/compact" | codebuddy -p --resume 01a1b532-… --output-format stream-json
#   → result 记录的 result 字段即 <conversation_history_summary>…
```

**③ 是最关键的发现**：项目现有的 `agent::run` 本来就是「prompt 写 stdin」，所以 codebuddy 的压缩**不需要任何新进程代码**。

`--output-format stream-json` 下最后一条记录形如：

```json
{"type":"result","subtype":"success","is_error":false,
 "result":"<conversation_history_summary>\n<summary>\n1. Primary Request and Intent:…"}
```

`codebuddy::parse_event`（`codebuddy.rs:117-154`）已经能解析这条记录（写 `final_text`、非 success 置 `error`），无需新增解析逻辑。

### 4.2 自定义指令

源码里 `extractManualCompactCommand` 的正则是：

```js
/^\/compact(?:\s+([\s\S]*))?$/.exec(text)   // → { customInstructions }
```

即 `"/compact 只保留接口约定和已改文件"` 会作为 `customInstructions` 传给摘要。**源码确认，未单独实测**。

### 4.3 三个 codebuddy 专属的坑

**① 会话按 cwd 分目录。** 实测路径是 `~/.codebuddy/projects/c-Users-tyl-AppData-Local-Temp-cbc-compact-probe2/<session>.jsonl`——目录名就是 cwd 的编码。压缩进程必须用与角色一致的 cwd（PM = `ws.root`，开发 = `ws.code_dir()`），否则 `--resume` 找不到会话。

**② 会话不存在时是报错，不是建空会话。** codebuddy 有 `--resume-create-missing` 这个「找不到就建新会话」的开关，默认关闭。**不要加**这个参数——保持「会话不存在即失败」，比 pi 的静默新建更安全。

**③ 别把摘要当回答渲染。** `result` 字段是一整段 `<conversation_history_summary>` XML，长度可观。压缩专用调用的输出只写日志、不进聊天记录/时间线正文。

补充：压缩不调用工具，**不需要 `-y`**（实测未加也成功）；若 `extra_args` 里本来带了 `-y`，也不影响。

---

## 5. 后端实现

### 5.1 模块布局

```
backend/src/agent/
├── rpc.rs        # 新增：pi 专用最小 JSONL 客户端
├── pi.rs         # 新增：rpc_plan()
├── codebuddy.rs  # 新增：compact_plan()
└── compact.rs    # 新增：编排 + 按 CLI 分派
```

### 5.2 `compact.rs`：编排层

```rust
pub struct CompactReport {
    /// 摘要长度，用于粗校验（两家都有）
    pub summary_chars: usize,
    /// 给用户看的一句话，例如「150000 → 约 32000 tokens」
    pub detail: String,
}

pub async fn run(
    cli: CliKind,
    cfg: &AgentConfig,
    cwd: &Path,
    session_id: &str,
    instructions: Option<&str>,
    timeout: Duration,
    logs_dir: &Path,
    reporter: &Reporter,
    stage: &str,
) -> Result<CompactReport> {
    match cli {
        CliKind::Pi => pi_compact(cfg, cwd, session_id, instructions, timeout, logs_dir, reporter, stage).await,
        CliKind::Codebuddy => {
            codebuddy_compact(
                cfg, cwd, session_id, instructions,
                (timeout.as_secs() / 60).max(1),   // agent::run 用「分钟」
                logs_dir, reporter, stage,
            ).await
        }
    }
}
```

> `reporter` 在 pi 分支用于把 `compaction_start/end` 写成时间线动作，在 codebuddy 分支作为 `agent::run` 的必需参数。

**pi 分支**：

```rust
async fn pi_compact(…) -> Result<CompactReport> {
    let plan = pi::rpc_plan(cfg, session_id)?;
    let mut command = serde_json::json!({ "id": "c1", "type": "compact" });
    if let Some(text) = instructions.map(str::trim).filter(|t| !t.is_empty()) {
        command["customInstructions"] = serde_json::Value::String(text.to_string());
    }
    let reply = rpc::request(&plan, cwd, command, timeout, logs_dir, stage).await?;
    if !reply.success {
        bail!(reply.error.unwrap_or_else(|| "压缩失败".into()));
    }
    let data = reply.data.unwrap_or_default();
    let before = data["tokensBefore"].as_u64().unwrap_or(0);
    let after = data["estimatedTokensAfter"].as_u64().unwrap_or(0);
    Ok(CompactReport {
        summary_chars: data["summary"].as_str().map(str::len).unwrap_or(0),
        detail: format!("{before} → 约 {after} tokens"),
    })
}
```

> `estimatedTokensAfter` 是 pi 的启发式估算，不是 provider 精确值，文案用「约」。

**codebuddy 分支**（复用 `agent::run`）：

```rust
async fn codebuddy_compact(
    cfg: &AgentConfig, cwd: &Path, session_id: &str, instructions: Option<&str>,
    timeout_minutes: u64, logs_dir: &Path, reporter: &Reporter, stage: &str,
) -> Result<CompactReport> {
    let plan = codebuddy::compact_plan(cfg, session_id)?;
    let prompt = match instructions.map(str::trim).filter(|t| !t.is_empty()) {
        Some(extra) => format!("/compact {extra}"),
        None => "/compact".to_string(),
    };
    let invocation = AgentInvocation {
        kind: AgentKind::Pm,          // 只影响日志前缀
        cli: CliKind::Codebuddy,
        stage: stage.to_string(),     // "compact-pm" / "compact-dev"
        prompt,                       // 走 stdin，已实测可被识别
        cwd: cwd.to_path_buf(),
        log_dir: logs_dir.to_path_buf(),
        timeout_minutes,
    };
    // 取消通道传 None：Phase 1 不支持中途取消
    let result = agent::run(invocation, plan, reporter, None).await?;
    if let Some(err) = result.error {
        bail!(err);
    }
    Ok(CompactReport {
        summary_chars: result.final_text.chars().count(),
        detail: format!("摘要 {} 字", result.final_text.chars().count()),
    })
}
```

`agent::run` 已经提供：超时、`kill_tree`、stderr 落盘、事件流解析、`AgentRunResult.error` 汇总。codebuddy 分支因此只有十几行。

### 5.3 `codebuddy.rs` 增加 `compact_plan`

```rust
/// `codebuddy -p --output-format stream-json [--resume <id>] [--model <m>]`，
/// 命令文本 "/compact [指令]" 由调用方通过 stdin 传入。
pub fn compact_plan(cfg: &AgentConfig, session_id: &str) -> Result<AgentCommandPlan> {
    let resolved = command::resolve(cfg, cfg.cli_kind(CliKind::Codebuddy))?;
    let mut args = vec![
        "-p".to_string(),
        "--output-format".to_string(),
        "stream-json".to_string(),
    ];
    let id = session_id.trim();
    if !id.is_empty() {
        args.push("--resume".to_string());
        args.push(id.to_string());
    }
    if let Some(model) = cfg.model.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
        args.push("--model".to_string());
        args.push(model.to_string());
    }
    args.extend(cfg.extra_args.iter().cloned());
    Ok(AgentCommandPlan { resolved, args })
}
```

注意与 `plan()` 的差异：**不加** `-y` / `--permission-mode bypassPermissions`（压缩不调工具，最小权限），也**不考虑** `--continue` 兜底（压缩必须精确命中会话）。

### 5.4 抽出会话级 agent 配置

`Runner::agent_cfg`（`orchestrator.rs:199-225`）里「绑定 CLI + 会话模型 + 命令回退」的逻辑压缩接口也要用，抽成自由函数，避免复制：

```rust
// orchestrator.rs
pub fn session_agent_cfg(
    cfg: &Config,
    cli: Option<CliKind>,
    model: Option<&String>,
    role: Role,
) -> AgentConfig
```

`Runner::agent_cfg` 改为调用它；HTTP handler 直接调它。

### 5.5 `server.rs`：路由与处理函数

```rust
.route("/tasks/{id}/compact", post(compact_task))
```

```rust
#[derive(Debug, Deserialize)]
struct CompactRequest {
    /// "pm"（默认）| "dev"
    #[serde(default)]
    target: Option<String>,
    /// 可选：告诉摘要重点保留什么
    #[serde(default)]
    instructions: Option<String>,
}

async fn compact_task(
    State(app): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<CompactRequest>,
) -> Result<StatusCode, ApiError> {
    let ws = open_ws(&app, &id)?;
    let state = load_state(&ws)?;
    if state.status.is_busy() {
        return Err(ApiError::conflict("任务正在执行，请等这一轮结束再压缩"));
    }

    let dev = req.target.as_deref() == Some("dev");
    let bound_cli = if dev { state.dev_cli } else { state.pm_cli };
    let cli = bound_cli.unwrap_or(if dev { CliKind::Codebuddy } else { CliKind::Pi });

    // 两家都支持，不再按 CLI 拒绝；只校验会话确实存在。
    // pi 的 --session-id 有则开、无则建，对空会话压缩会留下一个空会话文件；
    // codebuddy 的占位 PM ID 拿去 --resume 只会报错。
    let session_id = if dev {
        state.dev_session_id.clone().filter(|s| !s.trim().is_empty())
    } else if !ws.chat_path().is_file() {
        None
    } else if cli == CliKind::Codebuddy && !state.pm_session_established() {
        None
    } else {
        Some(state.pm_session_id.clone())
    };
    let Some(session_id) = session_id else {
        return Err(ApiError::bad_request(if dev {
            "开发会话还没建立，暂不能压缩"
        } else {
            "PM 会话还没开始，暂不能压缩"
        }));
    };

    // 双锁：保证没有进程正在占用这个会话
    let _task_guard = app.locks.try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("任务正在执行，请稍候"))?;
    let _chat_guard = app.chat_locks.try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("PM 正在回复，请稍候"))?;

    let cfg = app.cfg();
    let agent_cfg = orchestrator::session_agent_cfg(
        &cfg.config,
        bound_cli,
        if dev { state.dev_model.as_ref() } else { state.pm_model.as_ref() },
        if dev { Role::Dev } else { Role::Pm },
    );
    let cwd = if dev { ws.code_dir() } else { ws.root.clone() };   // 两家都要求 cwd 一致
    let logs_dir = ws.logs_dir();
    let bus = app.bus.clone();
    let app_bg = app.clone();
    let task_id = id.clone();
    let stage = if dev { "compact-dev" } else { "compact-pm" };
    let timeout_minutes = if dev {
        cfg.config.dev.timeout_minutes(DEFAULT_DEV_TIMEOUT_MINUTES)
    } else {
        cfg.config.pm.timeout_minutes(DEFAULT_PM_TIMEOUT_MINUTES)
    };

    tokio::spawn(async move {
        let _task_guard = _task_guard;
        let _chat_guard = _chat_guard;
        let reporter = Reporter::with_bus(&logs_dir, &task_id, bus);
        let result = match reporter {
            Ok(reporter) => compact::run(
                cli, &agent_cfg, &cwd, &session_id, req.instructions.as_deref(),
                Duration::from_secs(timeout_minutes * 60), &logs_dir, &reporter, stage,
            ).await,
            Err(err) => Err(err),
        };
        match result {
            Ok(report) => app_bg.publish_notice(
                &task_id,
                format!("上下文已压缩：{}", report.detail),
            ),
            Err(err) => app_bg.publish_notice(&task_id, format!("上下文压缩失败：{err:#}")),
        }
    });

    Ok(StatusCode::ACCEPTED)
}
```

配套：

1. `AppState::publish_notice(&self, id: &str, text: String)`——照抄 `publish_chat_event`（`server.rs:146-154`），`kind` 用 `"info"`、`agent` 为 `None`。正常路径不走它：结果用 `Reporter::info` 写进 `timeline.md`，压缩期间切走/刷新后回来仍能在轨迹里看到；只有 reporter 建不起来（日志目录不可写）时才用它兜底。
2. `AppState::set_compacting / compacting`：`taskId → {pm, dev}` 的旁路状态，经 `TaskDto.compactingPm / compactingDev` 暴露给前端，用于刷新/切会话后恢复「压缩中」。受理时置位（202 之前）、结束时清除。
3. 双锁取不到时不要立刻 409：复审/开发刚结束存在「状态已落盘、锁还没释放」的窗口，用 3 次 × 1 秒的短暂重试兜住。
4. `mod.rs` 里私有的 `kill_tree` 提到 `pub(crate)`，供 `rpc.rs` 超时复用。

### 5.6 错误语义表

| 情况 | HTTP | 文案 |
|---|---|---|
| 阶段正在执行 / 聊天进行中 | 409 | 任务正在执行，请等这一轮结束再压缩 |
| PM 会话未建立（codebuddy 占位 ID） | 400 | PM 会话还没开始，暂不能压缩 |
| 开发会话未建立 | 400 | 开发会话还没建立，暂不能压缩 |
| 已受理，后台执行 | 202 | —— |
| pi 返回 `success:false` | SSE `info` | 上下文压缩失败：<pi 原文> |
| codebuddy 非 0 退出 / `subtype != success` | SSE `info` | 上下文压缩失败：<stderr 尾部或 result 文本> |
| 超时 | SSE `info` | 上下文压缩失败：压缩超时（N 秒） |

---

## 6. 前端实现

### 6.1 `web/src/api.ts`

```ts
/** 手动压缩会话上下文（pi / codebuddy 均支持）。202 立即返回，结果走 SSE。 */
compactTask: (id: string, target: 'pm' | 'dev' = 'pm', instructions?: string) =>
  request<void>(`/tasks/${id}/compact`, {
    method: 'POST',
    body: JSON.stringify({ target, instructions }),
  }),
```

### 6.2 三个入口（工具行 1 个 + 弹层 2 个）

聊天区就是「你和 PM 的对话」，所以**工具行里的压缩只压 PM**；开发会话是 PM 派活时另起的，和输入框没有视觉关联，入口放进「本会话的模型」弹层，两个角色各一个。

| 位置 | 压缩谁 | 出现/禁用条件 |
|---|---|---|
| 工具行 `.composer-tools`（`SessionAgents` 右侧、发送按钮左侧） | PM | 固定显示；`hasChat` 为假时置灰（还没聊过 = 没有会话） |
| 弹层 · PM 行 | PM | 与工具行按钮共享状态，任一处点击两边一起转圈 |
| 弹层 · 开发行 | 开发 | `devSessionId` 为空（还没派过活）时置灰并说明原因 |

```ts
// ChatPanel.vue：工具行只发 pm
const canCompactPm = computed(() => Boolean(props.task?.hasChat))
const compactPmDisabled = computed(
  () => !props.task || !canCompactPm.value || busy.value || props.sending
    || Boolean(props.task?.chatRunning) || Boolean(props.compactingPm),
)
```

- 图标：两段向内收的箭头，与现有 `is-pause` / `is-resume` 的 SVG 风格一致；≤900px 收成 32px 纯图标。
- 点击 `emit('compact', 'pm' | 'dev')`，由 `App.vue` 统一发请求（保持「App.vue 是唯一状态持有者」）。
- **压缩状态按会话记**：`App.vue` 用 `pendingCompact: Record<taskId, {pm, dev}>` 做乐观登记，真实状态来自快照的 `task.compactingPm / task.compactingDev`（后端 `AppState.compacting` 维护）。切走会话不清状态，切回、刷新页面都能恢复「压缩中」；另有 15 分钟兜底定时器，避免 SSE 与快照都失效时按钮永远转圈。
- 压缩结束的 `info` 事件到达后要顺手 `scheduleRefresh()`：否则上一份快照里的 `compactingPm: true` 会把转圈卡住。
- 压缩期间不锁输入框（与 409 无关：后端用双锁判空窗期，用户照常聊天不会打断压缩，最多提示「PM 正在回复，请稍候」）。

### 6.3 提示文案

| 时点 | 文案（`publish_notice` 原文，前端原样弹） |
|---|---|
| 点击后 | 已开始压缩 PM 上下文，完成后提示结果 |
| pi 成功 | PM 上下文已压缩：150000 → 约 32000 tokens |
| codebuddy 成功 | 开发上下文已压缩：摘要 4210 字 |
| pi 空会话 | PM 上下文压缩失败：当前上下文太少，没有可压缩的内容 |
| 失败 | PM 上下文压缩失败：<原文> |

---

## 7. 可观测

| 产物 | pi | codebuddy |
|---|---|---|
| 协议/事件流 | `logs/compact-pm.jsonl` | 同（`agent::run` 自动写） |
| stderr | `logs/compact-pm.stderr.log` | 同 |
| 时间线 | `Reporter` 一行结论 | 同 |
| 会话文件 | 新增 `type:"compaction"` 条目（`summary` + `firstKeptEntryId`），原消息不删除 | 新增 `isSummary/isCompacted` 记录 + `<conversation_history_summary>` |
| 事件流里的压缩迹象 | `compaction_start` / `compaction_end`（`pi.rs:103-104` 已解析） | `result.result` 为摘要 XML；`PreCompact/PostCompact` hooks 可观测 |

会话文件位置（排查用）：

- pi：`~/.pi/agent/sessions/`，按 cwd 分组
- codebuddy：`~/.codebuddy/projects/<cwd 编码>/<sessionId>.jsonl`

---

## 8. 与其他压缩途径的关系

| 途径 | pi | codebuddy |
|---|---|---|
| 自动压缩 | `compaction.enabled`，阈值 `contextTokens > contextWindow - reserveTokens`（16384） | `autoCompactEnabled`（true），`autoCompactWindow`（200000，clamp 100k–1M） |
| 参数/开关 | `/compact`（TUI）、`compaction.reserveTokens / keepRecentTokens` | `--autocompact <auto\|tokens>`、`CODEBUDDY_AUTOCOMPACT_PCT_OVERRIDE`、`CODEBUDDY_PRE_MESSAGE_COMPACT(_PCT)` |
| 本方案 | 旁路 RPC 调 `compact` | `-p "/compact"` |
| 是否替代自动压缩 | 否，共存 | 否，共存 |

---

## 9. 测试计划

| 编号 | 路径 | 场景 | 期望 |
|---|---|---|---|
| T1 | pi | `rpc_plan` 参数 | 含 `--mode rpc`、`--session-id`；无 `--print`；空模型不产生 `--model ""` |
| T2 | pi | `read_reply` 解析 | 跳过非法行与干扰事件；命中匹配 id；`success:false` 带出 error |
| T3 | pi | 正常压缩 | 202；`compact-pm.jsonl` 有 response；会话文件新增 `compaction`；SSE 有 info |
| T4 | pi | 空会话 | 不产生垃圾会话文件；给出可读提示（需实测 pi 返回） |
| T5 | 两家 | 阶段执行中点按钮 | 409，不影响正在跑的进程 |
| T6 | 两家 | 压缩中发消息 | 409；前端已禁用输入框 |
| T7 | cb | `compact_plan` 参数 | 含 `-p`、`--output-format stream-json`、`--resume <id>`；**不含** `-y`、`--continue`、`--resume-create-missing` |
| T8 | cb | 正常压缩 | 202；`result.result` 含 `<conversation_history_summary>`；会话文件出现 `isSummary` |
| T9 | cb | cwd 不正确 | `--resume` 找不到会话 → 失败提示，不产生新会话 |
| T10 | cb | 自定义指令 | `/compact xxx` 生效（`customInstructions`） |
| T11 | 两家 | 模型不可用 | 后台失败，SSE 给出原始错误，任务状态不变 |
| T12 | 两家 | 超时 | 到时杀进程树，提示超时，状态不变 |
| T13 | 两家 | codebuddy / pi 会话按钮都可见 | 不再按 CLI 隐藏按钮 |

验证命令：

```bash
cd backend && cargo test && cargo fmt -- --check && cargo clippy
cd web && npm run build        # vue-tsc 是唯一类型检查关口
```

---

## 10. 分期

**Phase 1（本方案）**：`pm` 单目标、无自定义指令输入框、无取消、202 + SSE 提示；两条路径同时落地。

**Phase 2（可选）**：
- 压缩前弹输入框传自定义指令（两家都支持，见 §3.4 / §4.2）；
- 打开 `dev` 目标与「全部压缩」；
- 压缩前置预估（pi 可从 RPC `get_state` 拿水位；codebuddy 走 `/context` 不便于程序化，暂不做）；
- 取消能力（注册 job 通道，`/pause` 时杀掉压缩进程）。

**Phase 3（不建议）**：把 `agent::run` 整体切到长连接模式。只有在需要「运行中插话 / 动态改模型 / 实时 token 水位」时才值得，代价见 §3.1 的语义差异。

---

## 11. 证据与资料

### 11.1 pi

官方文档（Chrome DevTools 实抓，2026-11-07）：

- Compaction and Branch Summaries — https://pi.dev/docs/latest/compaction
- CLI Integration — https://pi.dev/docs/latest/cli-integration
- RPC Commands（`compact` / `set_auto_compaction`）— https://pi.dev/docs/latest/rpc-commands
- JSON Event Stream（`compaction_start/end`）— https://pi.dev/docs/latest/json
- Settings（`compaction.*`）— https://pi.dev/docs/latest/settings
- Slash Commands（`/compact [instructions]`）— https://pi.dev/docs/latest/slash-commands

本地实现（`@earendil-works/pi-coding-agent@1.4.0`）：

| 文件 | 用于确认 |
|---|---|
| `dist/modes/print-mode.js` | json/print 模式只调 `session.prompt()`，无命令通道 |
| `dist/core/agent-session.js` | `prompt()` 只拦截扩展命令；`compact()` 先 `abort()` |
| `dist/modes/rpc/rpc-mode.js` | `compact` 命令分发（417-426 行）；stdin `end` 立即 shutdown；无 session header |
| `dist/modes/rpc/jsonl.js` | 严格 LF 分帧 |
| `dist/core/compaction/*.js` | 摘要请求 `cacheRetention: "none"`；`tokensBefore` 重算 |

### 11.2 codebuddy

官方文档（Chrome DevTools 实抓，2026-11-07）：

- 无头模式 — https://www.codebuddy.cn/docs/cli/headless
- 斜杠命令（`/compact` 支持情况）— https://www.codebuddy.cn/docs/cli/slash-commands
- CLI 命令参考（`--autocompact`）— https://www.codebuddy.cn/docs/cli/cli-reference
- 设置（`autoCompactEnabled` / `autoCompactWindow`）— https://www.codebuddy.cn/docs/cli/settings
- 环境变量（`CODEBUDDY_AUTOCOMPACT_PCT_OVERRIDE` 等）— https://www.codebuddy.cn/docs/cli/env-vars

本机实测（`@tencent-ai/codebuddy-code@2.177.1`，Windows）：

| 测试 | 结果 |
|---|---|
| `-p "/compact" --no-session-persistence` | stdout 首条 user 消息是压缩系统提示词 → 被识别为压缩命令 |
| `-p --resume <id> "/compact" --output-format stream-json` | `result.subtype=success`，`result.result` 为 `<conversation_history_summary>…` |
| 压缩后检查会话 JSONL | 出现 `isSummary` / `isCompacted` / `<conversation_history_summary>` |
| `"/compact" \| codebuddy -p --resume <id> …` | 同样触发压缩 → 可复用 `agent::run` 的 stdin 通路 |
| 未加 `-y` | 压缩成功（摘要不调用工具） |
| 源码 `extractManualCompactCommand` | `/^\/compact(?:\s+([\s\S]*))?$/` → 支持自定义指令 |

> 版本差异提示：文档站为 v2.179.3，本机实测为 v2.177.1；实现前建议在目标版本再跑一次 §11.2 的三条命令。
