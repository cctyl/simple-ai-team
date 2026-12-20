# 跨午夜合并流排序问题：排查与修复记录

- 日期：2026-12-20 16:00–16:45（Asia/Shanghai）
- 会话：`task-27-20261219-204602`（EKA2L1 / N86；12-19 20:46:02 创建，12-20 05:19:26 交付，05:20:36 PM 最终总结）
- 代码范围：simple-ai-team 后端 `timeline` / `server`、Web `ChatPanel.vue`、Android `ChatScreen.kt` / `TimeFmt.kt`
- 触发方式：用户截图反馈“右边索引还没到底、滚动条已到底、PM 总结没回来”；lead 用 Chrome MCP 复核并用同一会话复现/验证。

## 1. 结论先说

1. **滚动条确实到了真实底部**：`scrollTop = scrollHeight - clientHeight`。
2. **但当时底部不是最新内容**：底部是 12-19 21:20 的 PM 回复；12-20 05:20:36 的 PM 交付总结已经写进 `chat.jsonl`，却因为合并流只按 `HH:MM:SS` 排序，被排到了 21:xx 前面（DOM 中部）。
3. **右侧坐标条没有骗人**：坐标条按 `chat.jsonl` 顺序显示，第 9 条提问在最后；但“当前态”取自 DOM 底部，底部停在 21:18 的提问，所以高亮落在第 3 条，看起来“还没到底”。
4. **PM 总结没有丢**：`chat.jsonl` 第 77 条，`at=2026-12-20 05:20:36`；`/api/tasks/task-27-20261219-204602/chat` 返回了它；修复后出现在页面底部。

## 2. 修复前证据

- 用户截图：`before-user-screenshot.png`（坐标条当前项不在底部、底部最后一行是 21:20 的 PM 回复）。
- lead 在 1204×819 复现：`before-repro-1204.png`。
- 修复前 DOM 实测（1204 宽，页面已加载完成）：
  - `.stream`：`scrollTop=34298`，`max=34298`（确实在底部）。
  - 共 236 行；最后一行是 21:20 的 PM 消息；第一条是 00:24 的事件。
  - 坐标条 9 个横杠，`on` 在第 3 个（21:18 的提问）；第 4–9 个（00:33、02:28、03:23、04:42、04:53、04:57）在下面。
  - PM 交付总结在行 191/236（05:20），被埋在中间。
  - `.r-user` 的 DOM 顺序：`00:33 → 02:28 → 03:23 → 04:42 → 04:53 → 04:57 → 21:00 → 21:06 → 21:18`。
- 修复前 `GET /activity?limit=100` 样例：`before-activity-sample.json`，`at` 只有 `HH:MM:SS`（如 `seq=148, at=05:19:26`）。
- `chat.jsonl` 一直是完整时间：`{"role":"pm","text":"本次交付了 EKA2L1…","at":"2026-12-20 05:20:36"}`。

## 3. 根因

- `ChatPanel.vue` 的 `feedRows` 把 `chatRows`、PM 折叠轮次、`traceRows` 合并后按 `clock` 排序，而 `clock` 来自 `clockOf()` 的 `HH:MM:SS`（`roleFeed` 里的时间戳也被降级成时刻）。
- 会话跨午夜后，`00:00–05:20` 的时刻字符串小于 `20:46–21:20`，于是次日所有内容被排到前一天晚上之前；`21:20` 是全天最大时刻，成为流底部。
- `TimelineEvent.at` 在历史解析（`parse_event_prefix` 原来只取 `rest[11..19]`）和实时 SSE（`%H:%M:%S`）两边都丢了日期，前端无法按完整日期排序。
- 坐标条（`railItems`）来自 `chatRows`（`chat.jsonl` 顺序，正确），当前态 `syncActiveMark` 却在贴底时取 DOM 最后一条 `.r-user`（被错误排序后的 21:18），因此出现“坐标条还没到底”的矛盾。

## 4. 修复内容

- 后端 `backend/src/timeline.rs`
  - `parse_event_prefix` 保留完整 `YYYY-MM-DD HH:MM:SS`；`parse_line` 的事件 `at` 为完整时间，阶段标题仍为 `—`。
  - `Reporter::emit` / `chat_changed` 实时事件使用完整时间。
  - 测试：`parses_framework_events_with_stable_shape`、`legacy_role_actions_parse_but_are_not_framework_events`、`multiline_action_detail_continuations_are_not_events` 更新期望；新增 `event_timestamps_keep_date_for_cross_midnight_ordering`、`live_events_use_full_date_timestamps`。
- 后端 `backend/src/server.rs`：5 处 `TimelineEvent.at` 发布点改为完整日期时间（chat / sync / notice / stop / 换单事件）。
- 前端 `web/src/components/ChatPanel.vue`
  - 新增 `fullStampOf` / `sortStampOf`；`chatRows`、`traceRows`、`roleFeed`（气泡/系统行/折叠轮次）统一使用完整时间戳；`traceRows` 的阶段标题沿用上一条完整时刻；`feedRows` 按完整 `sortKey` 排序。
- Android
  - `ChatScreen.kt` 轨迹行与事件详情时间改用 `TimeFmt.clock(event.at)`，避免连新后端后直接显示完整日期。
  - `TimeFmt.kt` 注释更新。
- 用例/报告
  - `docs/testcases/测试用例清单.md`：新增 `T-V05`（跨天会话排序与坐标条一致）；`T-U1` 基线 181 → 208。
  - `docs/EKA2L1-N86-全流程验收测试报告.md`：新增 §8.12。

## 5. 修复后验证（2026-12-20 16:30–16:45）

- 单测：`cargo test` → `208 passed; 0 failed`；`cargo test timeline` → 10 passed。
- 前端：`npm run build` → `vue-tsc -b && vite build` 通过。
- Android：`gradlew.bat :app:compileDebugKotlin` → `BUILD SUCCESSFUL in 1m 3s`（仅既有弃用警告）。
- 后端重启：`restart-backend.bat`；`/api/health` 正常；`/activity` 的 `at` 已为 `YYYY-MM-DD HH:MM:SS`（`after-activity-sample.json`）。
- Chrome MCP（页面硬刷新后，1204×819 与 1920×897 均核对）：
  - 载入后自动停在底部；`scrollTop = max`（1204：`45897/45897`）。
  - 最后一行：`05:20 | PM | assistant | 本次交付了 EKA2L1…`（完整总结可见）。
  - 坐标条第 9 条为 `on`；`.r-user` 顺序：`21:00 → 21:06 → 21:18 → 00:33 → 02:28 → 03:23 → 04:42 → 04:53 → 04:57`。
  - 真实点击坐标条第 8 条 → 高亮第 8 条，`.r-user` 04:53 定位到视口顶部附近，`回到最新` 按钮出现；点击「回到最新」→ 回到底部，高亮第 9 条，按钮消失。
  - 切到同日会话 `task-29-20261211-194459`：仍在底部、坐标条第 1 条高亮、最后一行 19:58 交付；切回 `task-27`：底部 05:20 总结、第 9 条高亮。
  - 控制台：无 error / warn。
- 截图：`after-fix-1204.png`、`after-fix-1920.png`。

## 6. 边界与后续

- 只修展示排序与时间戳格式，不修改 `chat.jsonl` / `timeline.md` / `state.json` / 任务数据。
- 本轮未重建 Android APK：旧 APK 连新后端时，轨迹页会直接显示完整 `YYYY-MM-DD HH:MM:SS`；重新构建安装后按 `HH:MM` 展示。
- 历史阶段标题仍用上一条事件的完整时刻（原设计），极端情况下若阶段标题与上一条事件间隔很久，可能略偏早；不影响本次跨午夜主问题。
- 新会话/跨日后的实时追加也走同一完整时间戳（已由 `live_events_use_full_date_timestamps` 钉住）。
