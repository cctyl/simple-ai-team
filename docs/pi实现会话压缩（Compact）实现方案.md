# 会话压缩（手动 Compact）实现方案

> 目标：在会话界面提供一个「压缩这个会话」按钮，用户点一下就能把 PM / 开发会话的历史上下文压缩成摘要，而不改变调度器现有的「一次性进程」主链路。
> 状态：设计稿，未实现。
> 关联文档：[Pi CLI 无头模式与会话恢复指南](./Pi-CLI-无头模式与会话恢复指南.md)、`backend/README.md`。

---

## 1. 要解决的问题

当前调度器对 pi 的每一次调用都是一次性进程（`pi --mode json --session-id <固定ID>`），逐阶段累积到同一个会话里：

- `Chatting` 阶段多轮聊天、`DevRunning → Reviewing(FAIL) → DevFixing` 反复打回，上下文会越来越大；
- 超过阈值时 pi 会**自动**压缩（`compaction.enabled` 默认开），但触发时机不可控，用户也没有「我现在就想压一下」的手段；
- pi 的 `/compact` 是**交互式 TUI 专属**斜杠命令，无头调用里根本发不进去。

所以需要一个由 UI 主动触发的压缩入口。

---

## 2. 结论：加一条「旁路」，不改主链路

**不把 `agent::run` 改造成 RPC 长连接**，而是新增一个用完即弃的 RPC 进程：

1. 用户点击 → `POST /api/tasks/{id}/compact`；
2. 后端在**该会话没有进程运行**的窗口期，用一个短命 `pi --mode rpc --session-id <同一个ID>` 进程打开同一个会话；
3. 往它的 stdin 写一行 `{"type":"compact"}`，读一行 `command == "compact"` 的 response；
4. 拿到 `tokensBefore / estimatedTokensAfter` 后关 stdin，进程自然退出；
5. 结果写时间线与 SSE，前端提示。

一行时序：

```
UI ──POST /compact──► AppState ──加锁──► spawn "pi --mode rpc --session-id X"
                                             │
                                   stdin: {"id":"c1","type":"compact"}
                                             │
                                   stdout: {"type":"response","command":"compact","success":true,"data":{...}}
                                             │
                                   stdin EOF → 进程退出（正常）
                     ◄──202 立即返回──────────┘   结果经 SSE / activity 回传
```

这条路径完全复用现有约束：不碰 `state.json` 状态机、不动 `Runner`、不新增常驻进程。

---

## 3. 现状与约束（代码证据）

### 3.1 当前确实是一次性模式

```12:35:backend/src/agent/pi.rs
/// `pi --mode json [--session-id <id>] [--model <model>]`，提示词走 stdin。
/// pi 的 `--session-id` 既是建立也是续聊：首次与打回复修传同一个固定 ID 即可。
pub fn plan(cfg: &AgentConfig, session: &Session<'_>) -> Result<AgentCommandPlan> {
    let resolved = command::resolve(cfg, cfg.cli_kind(CliKind::Pi))?;
    let mut args: Vec<String> = vec!["--mode".to_string(), "json".to_string()];
```

stdin 是「写完立刻关」：

```189:197:backend/src/agent/mod.rs
    // 提示词走 stdin，规避命令行长度与引号转义问题。
    if let Some(mut stdin) = child.stdin.take() {
        let prompt = invocation.prompt.clone();
        tokio::spawn(async move {
            let _ = stdin.write_all(prompt.as_bytes()).await;
            let _ = stdin.flush().await;
            let _ = stdin.shutdown().await;
        });
    }
```

### 3.2 一次性模式里没有命令通道

pi 本地实现（`%APPDATA%\npm\node_modules\@earendil-works\pi-coding-agent\dist`，v1.4.0）可以确认：

- `modes/print-mode.js` 的 `runPrintMode()` 只把 messages 依次喂给 `session.prompt()`，不读 stdin 命令；
- `core/agent-session.js` 的 `prompt()` 只拦截**扩展自定义**的 `/xxx` 命令（`_tryExecuteExtensionCommand`），内置 `/compact` 不在此列；
- `modes/rpc/rpc-mode.js` 才是唯一有命令分发的地方（未打包版本可直接读）：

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

- `AgentSession.compact()` 的注释写明它是「the manual entry point used by `/compact`, RPC, and extensions」。

### 3.3 为什么不把主链路改成 RPC

`agent::run`（`mod.rs:146-360`）的超时、`watch` 取消、`kill_tree`、stdout EOF 判定、三个 `tokio::spawn` 的收尾时序全部建立在「一次性进程」这个前提上。改 RPC 需要重写：

- JSONL 命令通道与 `id` ↔ response 关联；
- `prompt` response 只代表「已受理」，结束要等 `agent_settled`；
- 进程常驻后不能靠 stdout EOF 判断结束，退出只能靠 stdin EOF / 信号（RPC 没有 `shutdown` 命令）；
- PM 串行门、暂停/恢复、`state.json` 的 busy 语义都要重新推导。

代价远大于收益。本方案只在**阶段之间的空窗期**借用一次 RPC。

---

## 4. 必须踩准的六个坑

这一节是本方案的核心，实现时逐条对照。

### 坑 1：cwd 必须与角色一致，否则压的是另一个会话

`--session-id` 的语义是「打开**当前目录**下该 ID 的会话，没有就创建」。pi 的会话存储按工作目录分组（默认 `~/.pi/agent/sessions/`）。

而本项目的 cwd 分工是硬耦合：

| 角色 | cwd | 代码 |
|---|---|---|
| PM | 会话元数据目录 `ws.root` | `orchestrator.rs` 里 PM 的 `AgentInvocation.cwd` |
| 开发 | 用户真实项目 `ws.code_dir()` | `workspace.rs::code_dir()` |

**压缩进程必须用对应角色的 cwd**，否则会打开/新建一个空会话，压缩"成功"但原会话一点没变——这是本方案最容易犯且最难察觉的 bug。

### 坑 2：stdin 不能写完就关

`rpc-mode.js` 里：

```js
const onInputEnd = () => { void shutdown(); };
process.stdin.on("end", onInputEnd);
```

`handleInputLine` 是 `void` 调用的异步函数，而 `end` 会立刻走 `shutdown()` → `process.exit()`。所以：

- ❌ `echo '{"type":"compact"}' | pi --mode rpc ...`（管道 EOF 抢跑，压缩被截断）
- ✅ 写命令行 → **保持 stdin 打开** → 读到 response → 再 `drop(stdin)` 触发正常退出

### 坑 3：`compact()` 会先 abort

`AgentSession.compact()` 第一件事是 `await this.abort()`。如果此时有阶段进程正在跑同一个会话，等于把活干到一半的 agent 打断，还可能并发写同一个会话文件。

因此压缩**必须**在「没有任何进程占用该会话」时执行：用 `app.locks` + `app.chat_locks` 双锁保证，与 `retry_chat`（`server.rs:1382-1389`）同样的写法。

### 坑 4：会话不存在会被"创建"

pi 的 `--session-id` 是「有则开、无则建」。对一个从没聊过的会话执行压缩，会留下一个空的会话文件。

对策：

- PM：仅当 `ws.chat_path().is_file()`（`TaskDto.has_chat` 就是这么算的，见 `server.rs:451`）或状态已离开 `Chatting` 时允许；
- 开发：仅当 `state.dev_session_id` 有值（第一次派发后才写）时允许；
- 兜底：把 pi 返回的 `success:false` / `error` 原文透出，提示「会话还没有可压缩的内容」。

> ⚠️ 空会话时 pi 的具体返回需要实测确认（见 §9 测试用例 T4），实现时以实测为准。

### 坑 5：模型参数要跟会话走

压缩摘要是一次额外的 LLM 调用，用的是会话当前的模型。`state.pm_model / dev_model` 里存了会话级覆盖值，必须透传 `--model`；否则会回落到 provider 默认模型，甚至因为默认模型没有凭据而启动失败。

注意不要传空串：`pi --model ""` 会报错，必须先过滤（参考 `orchestrator.rs::agent_cfg` 的 `.filter(|m| !m.trim().is_empty())`）。

### 坑 6：目前只有 pi 支持

codebuddy 没有对应的压缩命令。`pm_cli / dev_cli` 不是 `pi` 时：后端返回 400，前端直接不渲染按钮。

---

## 5. 后端实现

### 5.1 新增 `backend/src/agent/rpc.rs`：最小 JSONL RPC 客户端

只做一件事：**启动一个 RPC 进程、发一条命令、等它的 response、优雅退出**。不追求通用性。

```rust
//! 短命 RPC 客户端：只为「发一条命令拿一个响应」而存在。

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
    logs_dir: &Path,          // 事件流与 stderr 落盘，便于事后排查
    stage: &str,              // 例如 "compact-pm"
) -> Result<RpcReply> {
    let mut cmd = command::build_command(&plan.resolved, &plan.args);
    cmd.current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn()?;

    let command_id = "c1";
    // ① 写命令行，但不关闭 stdin（坑 2）
    let mut stdin = child.stdin.take().context("获取 stdin 失败")?;
    let mut line = serde_json::to_vec(&command)?;
    line.push(b'\n');
    stdin.write_all(&line).await?;
    stdin.flush().await?;

    // ② stderr 单独落盘（RPC 的日志全在这里）
    tokio::spawn(drain_stderr(child.stderr.take(), logs_dir.join(format!("{stage}.stderr.log"))));

    // ③ 读 stdout，直到拿到匹配 id 的 response
    let reply = match tokio::time::timeout(
        timeout,
        read_reply(child.stdout.take()?, command_id, logs_dir, stage),
    ).await {
        Ok(result) => result?,
        Err(_) => {
            // 超时：必须杀进程树（node 可能还挂着子进程），kill_on_drop 不够
            if let Some(pid) = child.id() { kill_tree(pid).await; }
            bail!("压缩超时（{} 秒）", timeout.as_secs());
        }
    };

    // ④ 收到结果后再关 stdin → EOF → 进程正常退出（坑 2）
    drop(stdin);
    let _ = tokio::time::timeout(Duration::from_secs(20), child.wait()).await;
    Ok(reply)
}
```

`read_reply` 的要点：

- 逐行读，跳过非法 JSON 行（与 `parse_stdout` 一致的容错姿态），整行原文写进 `logs/<stage>.jsonl`；
- 只认 `type == "response"` 且 `id == command_id` 的行；
- RPC **不会**像 json 模式那样先输出 session header（`rpc-mode.js` 里没有 `getHeader`），所以第一行就可能是 response，不要预设跳过；
- 中间的 agent 事件（如 `compaction_start` / `compaction_end`）可以顺手翻译成时间线文案，风格与 `pi.rs::parse_event` 保持一致。

### 5.2 `pi.rs` 增加压缩用的参数构造

与 `plan()` 并列，避免复用 `--mode json` 的逻辑：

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

### 5.3 新增 `backend/src/agent/compact.rs`：编排层

```rust
pub struct CompactOutcome {
    pub tokens_before: u64,
    pub tokens_after: u64,
    pub summary_chars: usize,
}

pub async fn compact_session(
    cfg: &AgentConfig,
    cwd: &Path,
    session_id: &str,
    instructions: Option<&str>,
    timeout: Duration,
    logs_dir: &Path,
    stage: &str,
) -> Result<CompactOutcome> {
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
    Ok(CompactOutcome {
        tokens_before: data["tokensBefore"].as_u64().unwrap_or(0),
        tokens_after: data["estimatedTokensAfter"].as_u64().unwrap_or(0),
        summary_chars: data["summary"].as_str().map(str::len).unwrap_or(0),
    })
}
```

> `estimatedTokensAfter` 是 pi 的启发式估算，不是 provider 精确值；文案里要写「约」。

### 5.4 抽出会话级 agent 配置

`Runner::agent_cfg`（`orchestrator.rs:199-225`）里有 20 行「绑定 CLI + 会话模型 + 命令回退」的逻辑，压缩接口也要用。**不要复制粘贴**，抽成自由函数：

```rust
// orchestrator.rs
pub fn session_agent_cfg(cfg: &Config, cli: Option<CliKind>, model: Option<&String>, role: Role) -> AgentConfig
```

`Runner::agent_cfg` 改为调用它；HTTP handler 直接调它。

### 5.5 `server.rs`：路由与处理函数

路由（放在 `pause` / `resume` 旁边）：

```rust
.route("/tasks/{id}/compact", post(compact_task))
```

处理函数：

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
    let cli = if dev { state.dev_cli.unwrap_or(CliKind::Codebuddy) }
              else { state.pm_cli.unwrap_or(CliKind::Pi) };
    if cli != CliKind::Pi {
        return Err(ApiError::bad_request("当前会话用的是 codebuddy，不支持手动压缩"));
    }

    let session_id = if dev {
        state.dev_session_id.clone().filter(|s| !s.trim().is_empty())
    } else {
        Some(state.pm_session_id.clone())
    };
    let Some(session_id) = session_id else {
        return Err(ApiError::bad_request("开发会话还没建立，暂不能压缩"));
    };

    // 双锁：与 retry_chat 一致，保证没有进程正在占用这个会话（坑 3）
    let _task_guard = app.locks.try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("任务正在执行，请稍候"))?;
    let _chat_guard = app.chat_locks.try_acquire(&id)
        .ok_or_else(|| ApiError::conflict("PM 正在回复，请稍候"))?;

    let cfg = app.cfg();
    let agent_cfg = orchestrator::session_agent_cfg(
        &cfg.config,
        if dev { state.dev_cli } else { state.pm_cli },
        if dev { state.dev_model.as_ref() } else { state.pm_model.as_ref() },
        if dev { Role::Dev } else { Role::Pm },
    );
    let cwd = if dev { ws.code_dir() } else { ws.root.clone() };  // 坑 1
    let bus = app.bus.clone();
    let logs_dir = ws.logs_dir();
    let app_bg = app.clone();
    let task_id = id.clone();
    let stage = if dev { "compact-dev" } else { "compact-pm" };

    tokio::spawn(async move {
        let _task_guard = _task_guard;
        let _chat_guard = _chat_guard;
        let reporter = Reporter::with_bus(&logs_dir, &task_id, bus);
        let result = match reporter {
            Ok(reporter) => compact::compact_session(
                &agent_cfg, &cwd, &session_id, req.instructions.as_deref(),
                Duration::from_secs(600), &logs_dir, stage,
            ).await,
            Err(err) => Err(err),
        };
        match result {
            Ok(out) => app_bg.publish_notice(
                &task_id,
                format!("上下文已压缩：{} → 约 {} tokens", out.tokens_before, out.tokens_after),
            ),
            Err(err) => app_bg.publish_notice(&task_id, format!("上下文压缩失败：{err:#}")),
        }
    });

    Ok(StatusCode::ACCEPTED)
}
```

配套两件小事：

1. `AppState` 增加 `publish_notice(&self, id: &str, text: String)`，实现照抄 `publish_chat_event`（`server.rs:146-154`），但 `kind` 用 `"info"`、`agent` 为 `None`。
2. `run` 里私有的 `kill_tree` 提到 `pub(crate)`，供 RPC 超时清理复用。

### 5.6 错误语义表

| 情况 | HTTP | 文案 |
|---|---|---|
| 阶段正在执行 / 聊天进行中 | 409 | 任务正在执行，请等这一轮结束再压缩 |
| CLI 不是 pi | 400 | 当前会话用的是 codebuddy，不支持手动压缩 |
| 开发会话未建立 | 400 | 开发会话还没建立，暂不能压缩 |
| 已受理，后台执行 | 202 | —— |
| 后台失败 | SSE `info` 事件 | 上下文压缩失败：<pi 原文> |

---

## 6. 前端实现

### 6.1 `web/src/api.ts`

```ts
/** 手动压缩会话上下文（仅 pi 会话）。202 立即返回，结果走 SSE。 */
compactTask: (id: string, target: 'pm' | 'dev' = 'pm', instructions?: string) =>
  request<void>(`/tasks/${id}/compact`, {
    method: 'POST',
    body: JSON.stringify({ target, instructions }),
  }),
```

### 6.2 按钮位置

放在 `ChatPanel.vue` 的 `.composer-tools` 里、`SessionAgents` 左侧（对话输入框上方工具区）。`ChatPanel` 需要新增两个 prop：`compacting: boolean`（运行态）与 `compact` 事件。

```ts
const canCompact = computed(() =>
  props.task?.status !== 'chatting' || props.task?.hasChat,
)
const compactDisabled = computed(() =>
  busy.value || props.sending || Boolean(props.task?.chatRunning)
  || props.task?.pmCli !== 'pi'      // 坑 6
  || props.compacting,
)
```

- 图标：两段向内收的箭头（压缩语义），与现有 `is-pause` / `is-resume` 的 SVG 风格一致；
- 点击 `emit('compact')`，由 `App.vue` 统一发请求（保持「`App.vue` 是唯一状态持有者」的约定）；
- `compacting` 由 `App.vue` 的 ref 控制，202 返回后置 true，收到 `info` 类 SSE 事件或 `loadTask` 轮询到变化后置 false；
- 压缩期间禁用发送按钮与输入框，避免用户看到 409 才知道撞车；
- 「开发会话」入口：先只做 `pm`，`dev` 预留字段与接口。若要做，放在同一个按钮的下拉菜单里，`devCli !== 'pi' || !devSessionId` 时隐藏。

### 6.3 提示文案

| 时点 | 文案 |
|---|---|
| 点击后 | 已开始压缩当前会话，完成后会在这里提示 |
| 成功（SSE info） | 上下文已压缩：150000 → 约 32000 tokens |
| 失败 | 上下文压缩失败：<pi 原文> |

---

## 7. 可观测

- `logs/compact-pm.jsonl` / `logs/compact-pm.stderr.log`：原始协议流与 stderr，排查首选；
- `timeline.md` 与 `/activity`：由 `Reporter` 写入，用户看得到的只有一行结论；
- 会话文件里会出现一条 `type: "compaction"` 条目（`summary` + `firstKeptEntryId`），原始消息**不会被删除**；
- 后续阶段用 `--mode json` 跑起来时，会看到 `compaction_start` / `compaction_end` 事件照旧（`pi.rs:103-104` 已解析），可用来对照 token 是否真的降下来了。

---

## 8. 与其他压缩途径的关系

| 途径 | 触发者 | 本方案是否替代 |
|---|---|---|
| 阈值自动压缩 | pi 自己（`contextTokens > contextWindow - reserveTokens`） | 否，两者共存 |
| `/compact` | 交互式 TUI 用户 | 是（无头环境下等价物） |
| `set_auto_compaction` | RPC 客户端 | 不做，保持默认开 |
| `compaction.reserveTokens / keepRecentTokens` | `settings.json` | 不做，属于调参而非功能 |

顺带说明：`compaction.modelOverrides`、`keepRecentTokens` 这类参数属于「让自动压缩更早/更狠」，与本按钮不冲突，也不建议在代码里硬编码。

---

## 9. 测试计划

| 编号 | 场景 | 期望 |
|---|---|---|
| T1 | `pi::rpc_plan` 参数构造 | 含 `--mode rpc`、`--session-id`；不含 `--print`；空模型不产生 `--model ""` |
| T2 | `rpc::read_reply` 解析 | 跳过非法 JSON 行与干扰事件；命中 `type=response` + 匹配 id；`success:false` 时带出 `error` |
| T3 | 正常压缩（真实任务） | 202；`logs/compact-pm.jsonl` 有 response；会话文件新增 `compaction` 条目；前端收到 info 事件 |
| T4 | 空会话 / 从没聊过 | 不产生垃圾会话文件；给出可读提示（**需实测 pi 的返回**） |
| T5 | 阶段执行中点按钮 | 409，文案正确，不影响正在跑的进程 |
| T6 | 压缩进行中发消息 | 409；前端已禁用输入框，正常路径下点不到 |
| T7 | codebuddy 会话 | 后端 400；前端不渲染按钮 |
| T8 | 模型不可用 | 后台失败，SSE 给出 pi 原文，任务状态不变 |
| T9 | 超时 | 600s 后杀进程树，提示超时，状态不变 |
| T10 | cwd 正确性（坑 1） | 压缩 PM 会话后，下一次 `--mode json` 的上下文确实变小，而不是出现新会话文件 |

验证命令：

```bash
cd backend && cargo test && cargo fmt -- --check && cargo clippy
cd web && npm run build        # vue-tsc 是唯一类型检查关口
```

---

## 10. 分期

**Phase 1（本方案）**：`pm` 单目标、无 instructions、无取消、202 + SSE 提示。

**Phase 2（可选）**：
- 压缩前弹输入框传 `customInstructions`（pi 支持 `Focus on code changes` 这类指令）；
- 增加 `dev` 目标与「全部压缩」；
- `set_auto_compaction` 开关；
- 压缩前置预估（若能从 `get_state` 拿到 `contextTokens`，可先提示「当前约 N tokens」）。

**Phase 3（不建议）**：把 `agent::run` 整体切到 RPC 长连接。只有在需要「运行中插话 / 动态改模型 / 实时 token 水位」时才值得做，且必须重做 §3.3 列出的全部语义。

---

## 11. 资料与证据

**官方文档**（Chrome DevTools 实抓，2026-11-07）：

- Compaction and Branch Summaries — https://pi.dev/docs/latest/compaction
- CLI Integration（Print / JSON / RPC 三模式对比）— https://pi.dev/docs/latest/cli-integration
- RPC Commands（`compact` / `set_auto_compaction`）— https://pi.dev/docs/latest/rpc-commands
- JSON Event Stream（`compaction_start` / `compaction_end`）— https://pi.dev/docs/latest/json
- Settings（`compaction.enabled / reserveTokens / keepRecentTokens`）— https://pi.dev/docs/latest/settings
- Slash Commands（`/compact [instructions]` 为交互式命令）— https://pi.dev/docs/latest/slash-commands
- Command Line（`--session-id` 语义）— https://pi.dev/docs/latest/cli

**本地实现**（`@earendil-works/pi-coding-agent@1.4.0`）：

| 文件 | 用于确认 |
|---|---|
| `dist/modes/print-mode.js` | json/print 模式只调 `session.prompt()`，无命令通道 |
| `dist/core/agent-session.js` | `prompt()` 只拦截扩展命令；`compact()` 先 `abort()` |
| `dist/modes/rpc/rpc-mode.js` | `compact` 命令分发；stdin `end` 立即 shutdown；无 session header |
| `dist/modes/rpc/jsonl.js` | 严格 LF 分帧 |
| `dist/core/compaction/*.js` | 摘要请求 `cacheRetention: "none"`，`tokensBefore` 重算逻辑 |
