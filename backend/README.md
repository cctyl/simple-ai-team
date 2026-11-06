# ai-team：AI 团队调度器（纯聊天版）

Pi 当项目经理，CodeBuddy 当开发。**只有网页一个入口**：你在聊天里说需求，
PM 判断自己做还是交给开发，框架负责启动进程、校验文件、推进状态。

## 1. 三个铁律

1. **agent 之间不直接通讯**，一切经框架中转。
2. **文件才是事实**：文档、`REPORT.md`、`REVIEW-<n>.md` 的 `CHECK:` 行是唯一完成证据，
   模型说“我做完了”不算。
3. **记忆靠会话 ID**：角色（PM/开发）与 CLI 类型（pi / codebuddy）是两个独立维度，
   四种组合都支持。pi 用固定 `--session-id`；codebuddy 首次抓 ID，之后 `--resume`。

```
你 ──聊天──> 框架 ai-team ──spawn──> PM（pi）：写文档、判断派发、检查
                    │
                    └──spawn──> 开发（codebuddy）：在项目目录改代码
```

代码不在调度器仓库里跑：打开哪个目录，开发就在哪个目录改。

## 2. 环境要求

| 依赖 | 说明 |
|---|---|
| Rust | 1.85+（edition 2024） |
| Node.js | 18.20+（两个 CLI 都靠它跑） |
| `pi` | PM CLI，`pi --version` 能输出版本 |
| `codebuddy` | 开发 CLI，`codebuddy --version` 能输出版本 |

## 3. 启动

```powershell
cd backend

cargo run -- doctor                 # 环境自检，不消耗模型额度
cargo run -- doctor --dir D:\项目    # 顺带检查目录可写
cargo run -- serve --port 8787      # 启动 Web（只绑 127.0.0.1）
```

打开 `http://127.0.0.1:8787`。前端开发模式：

```powershell
cd web
npm run dev        # 8788，/api 代理到 8787
```

另有只读命令：`cargo run -- list`、`cargo run -- show <任务ID>`。

## 4. 一次交互

1. 左侧「打开目录」→ 新建会话（状态 `Chatting`）。
2. 和 PM 聊需求。PM 只读回答、可以改文档，不改源码。
3. PM 判断：
   - 文档/README/CHANGELOG/文案类 → 自己动手；
   - 需要改代码 → 先把任务整理成任务书（目标 / 范围 / 不做 / 验收），再调 `POST /control/dev` 派发。
4. 框架把任务书落成 `assign/ASSIGN.md`（旧的归档成 `ASSIGN-00N.md`），等 PM 退出再后台执行「开发 → 检查」。
   用户原话只汇总进 `input/REQUIREMENT.md` 当背景，不会转给开发。
5. 检查 PASS 自动交付；FAIL 打回开发，超过 5 次进 `Paused`。

## 5. 控制接口（PM 用 curl 调用）

前缀 `/api/tasks/{id}/control`，请求头 `X-AiTeam-Token`（令牌在会话目录 `control.token`）。

| 方法 | 路径 | 行为 |
|---|---|---|
| GET | `/status` | 查询运行态（idle/running/paused/delivered） |
| POST | `/dev` | 派发开发，`goal` 是任务书正文；运行中 409，`goal` 不足 20 字 400 |
| POST | `/plan` | 只写三份文档，写完停下等审核；`goal` 作为本次范围写进提示词 |
| POST | `/prototype` | 只画原型，写完停下等审核；`goal` 作为页面清单写进提示词 |
| POST | `/pause` | 停掉当前任务 |
| POST | `/resume` | 从暂停处继续 |
| POST | `/commit` | 受控 git 提交 |

接口**一律立即返回**，长任务在后台执行，进度走 SSE。`/dev`、`/plan`、`/prototype`
的 **202 只代表“已受理/已排队”**，真正执行在本轮聊天结束、PM 退出之后；PM 收到 202
只能说“已开始/已排队”，不能宣布“已生成/已完成”，完成以框架事件或文件为准。

另有一个**用户按钮接口**（不由 PM 调用）：`POST /api/tasks/{id}/context`。
让 PM 通读项目目录，在项目根写出 `AGENTS.md`（概览、命令、目录结构、入口、主要流程、
编码约定、改代码注意）；已有该文件时增量合并。校验只看文件（≥400 字节 + 必需章节），
完成后回到进入前的状态，执行中或暂停时返回 409。

## 6. 目录

```
<项目目录>/.ai-team/task-N-<时间戳>/
├── assign/ASSIGN.md          本次任务书（PM 写，开发只按它干活）；旧的归档为 ASSIGN-00N.md
├── input/REQUIREMENT.md      框架从聊天汇总（背景与追溯）
├── docs/                     REQUIREMENT / ACCEPTANCE / HANDOFF / CHANGELOG / archive
├── report/                   REPORT / REVIEW-<n> / DELIVERY
├── logs/                     timeline.md、<阶段>.jsonl、<阶段>.prompt.md、scheduler.log
├── chat.jsonl                user / pm / event / report
├── control.token
└── state.json                状态台账（原子写）
```

旧会话的 `docs/iterations/REQ-xxx/` 会自动读取最新的那一份，不需要搬迁。

原型**不在**会话目录：新会话写到项目里的 `docs/prototype/`（用户直接能看到）；
旧会话仍回退读 `.ai-team/task-*/prototype/`。原型完成后，聊天事件附带 HTML 文件名按钮，
按钮指向 `GET /api/file/<项目绝对路径>`（例如
`/api/file/F:/Project/simple-backup/docs/prototype/index.html`），**地址里不含会话 ID**；
后端校验该路径落在某个已登记项目内，再直接返回文件并带上正确 MIME，HTML 里的相对 CSS/JS 也能加载。
旧事件里的相对路径（`/api/file/docs/prototype/...`）仍兼容，按最近打开的项目查找。

## 7. 配置

- `config.json`（静态）：`pm`/`dev` 各自的 `cli`、`command`、`timeoutMinutes`、`extraArgs`，
  `maxRejectCount`（默认 5）、`artifactRetry`（默认 2）、`settingsDb`。
- 设置库 SQLite（`data/ai-team.db`）：设置面板里改的 CLI 类型、模型、超时。

网页「⚙ 设置」读写 `/api/config`；保存不改写 `config.json`。

## 8. 端口

| 端口 | 含义 |
|---|---|
| 8787 | 后端服务 |
| 8788 | 前端开发服务器 |
| 10000、10010… | 被开发的产品自己的端口（由 PM 在 HANDOFF 里分配） |

## 9. 失败处理

找不到 CLI、启动失败、超时、退出码非 0、文档重试后仍不合格、开发没有报告、
检查没有 `CHECK` 结论、打回超限 → 进入 `Paused` 并记录原因。

暂停后可聊天、看日志、手动继续；右侧面板有唯一的「暂停 / 继续」按钮。
