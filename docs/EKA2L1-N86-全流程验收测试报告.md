# EKA2L1 N86 卡死与开机时间问题 — simple-ai-team 全流程验收测试报告

> 测试角色：simple-ai-team 的**非技术用户**（只描述现象、提验收要求，不直接改 EKA2L1 代码）。
> 被测软件：整改后的 simple-ai-team（含上一轮 F18–F20 修复，2026-12-19 10:06 构建，8787 端口）。
> 被测项目：`D:/project/EKA2L1`（Symbian 模拟器 EKA2L1，Nokia N86 / RM-486 固件，Android 真机 OnePlus 3）。
> 测试日期：2026-12-19 20:46 — 2026-12-20 05:35（Asia/Shanghai；AI 团队 05:19:26 交付、05:20:36 汇报；用户侧复验至 05:35）。
> 证据目录：`docs/evidence/eka2l1-20261219/`（含 `lead-notes.md`、`lead-final/`）；任务目录：`D:/project/EKA2L1/.ai-team/task-27-20261219-204602/`。

## 1. 结论

**一句话结论：开机日期/时间问题已修复并有多次冷启动实测；13 项卡死修复 8 项、38 部分修复、09/45/24/28 共 4 项仍未解决；19 项非卡死异常已逐项归因但未在最新 APK 复测。AI 团队在“用户确认接受 8 通过/5 遗留”的收口口径下完成检查、独立测试与交付；按最初的 13/13 验收标准，本次仍未全部通过，不宣称“全部解决”。**

| 项目 | 最终结果 | 说明 |
| --- | --- | --- |
| 13 项卡死 | **通过 8 项**：07 互联网收音机、29 标记、31 多媒体资料、43 RealPlayer、46 单键拨号、47 记事本、49 计算器、53 设置；**部分 1 项**：38 同步；**未解决 4 项**：09 电子邮件、45 蓝牙、24 调频收音机、28 许可证 | 原始验收 AC-7 要求 13 项全部通过；按用户 2026-12-20 02:28/03:23 时间盒与 04:53 提醒确认的收口口径（8 通过、5 未通过/部分如实列遗留）通过。**按原 13/13 标准仍不通过。** |
| 开机日期/时间 | **已修复** | 最终 APK 冷启动 3 次（团队）+ 1 次（独立测试）+ 2 次（用户侧）均无「日期 02/01/2010」「时间 09:00」向导；状态栏为本地时间、与手机一致并逐分钟走时；日期 `12/20/2026 Sun` 正确。详见 §5.5、§7.1。 |
| 19 项非卡死异常 | **已逐项归因，均未在最终 APK 复测**，不算已修复 | 详见 §5.4、§9.1。 |
| 固件/用户数据 | **保持完整** | SYM.ROM SHA-256 与基线一致；devices.yml 仍 RM-486；`firstInstallTime` 未变；未卸载/清数据；最终 APK `adb install -r` 覆盖安装。 |
| 流程/交付 | **已交付**（`status=delivered`，05:19:26） | 执行清单 3/3、REVIEW-5/6 通过、TEST-1 通过、`DELIVERY.md` 产出、PM 05:20:36 最终汇报。 |
| 流程问题 | 见 §8 | 核心是本轮“用户接受部分结果后 AC-7/TC-7 未同步”，导致检查连续 3 次不通过（REVIEW-2/3/4）、触发框架反思；另有框架以用户口吻注入反思消息、PM 多次停/重派开发、19 项未复测、证据版本边界等。 |

**最终 APK**：`D:/project/EKA2L1/src/emu/android/app/build/outputs/apk/release/app-release-signed.apk`，SHA-256 `4251581322c3780a2d2d4602aa5c3bfae540cf8d3b3e6b62d6dd2d5152c423e6`，设备 `lastUpdateTime=2026-12-20 04:16:33`、`versionCode=12`/`versionName=0.1.0`。

**对“是否全部解决”的直接回答**：没有。时间问题解决了；卡死类解决 8/13（另有 38 从宿主崩溃变为 guest 应用自身崩溃，09 从宿主崩溃变为退出死锁）；24/28/45 仍会卡死；19 项非卡死异常未复测。详见 §9 遗留与风险。

## 2. 被测对象与环境

### 2.1 simple-ai-team（整改后的本软件）

- 运行实例：`backend/target/debug/ai-team.exe`（2026-12-19 10:06:28 构建；含上一轮 F18–F20 修复），`http://127.0.0.1:8787`。
- 新会话：`task-27-20261219-204602`（工作区 `EKA2L1`；20:46:02 创建）。
- 模型（用户指定）：PM / 开发 / 测试三角色统一 **`shangtang/deepseek-flash`**；`state.json` 中 `pmModel`/`devModel`/`testModel` 均为该值，界面底栏三处一致；独立测试由 `TEST` 角色执行。
- 本轮未修改 simple-ai-team 源码/配置；用户侧操作全部通过 **Chrome MCP** 在网页上点击/输入/截图（未用 API 直接建会话、发消息、改状态）。仅在 final 阶段为观察日志读取过任务目录文件与设备 adb 只读信息。
- 本轮 AI 团队运行概况：执行清单最终 3 步；开发会话轮换 5 次（devSessionSeq=5）；PM 检查 6 次（REVIEW-1~6：通过 1/5/6，不通过 2/3/4）；开发上下文压缩 2 次（00:30、04:35）；PM 上下文压缩 1 次（04:42 反思前）；框架反思 1 次（capReflections=1）；独立测试 1 次（TEST-1 通过）；最终交付 05:19:26。

### 2.2 EKA2L1 项目与真机

- 项目：`D:/project/EKA2L1`；HEAD `4811fbe9e`；起始工作区有 **31 项未提交改动**（前序 task-27 的源码工作，含诊断/部分修复；`src/emu/common/{include/common/diagnostics.h,src/diagnostics.cpp}` 为未跟踪文件）。
- **关键基线事实**：设备上原有 APK 是 **2026-12-17 19:24 构建 / 19:39 安装**（`versionCode=12`、`versionName=0.1.0`），**不包含当前工作区全部未提交源码改动**。因此用户最初观察到的卡死/时间问题来自旧 APK；第 2 步先按当前源码重建安装再验证。
- 真机：OnePlus A3003（`ONEPLUS_A3003`，Android 9，`adb` 序列号 `9efe83aa`），USB 在线；EKA2L1 包 `com.github.eka2l1`。
- 设备数据根：`/sdcard/EKA2L1/`；RM-486 固件、`data/devices.yml`、`data/roms/rm-486/SYM.ROM`（41MB；软件版本 30.101）；配置 `boot-startup-entry: phone`。
- 签名：基线 APK 为 Android Debug 证书（`~/.android/debug.keystore`，SHA-256 `b4a18948...`）；后续覆盖安装使用同一 debug 证书，`adb install -r`，未卸载、未清数据、未动固件资源。
- 基线备份（`<会话>/baseline/`）：`base.apk`（107,531,709 B）、`eka2l1_backup.tar`（193,341,440 B / 10,956 条目）、`eka2l1_root_snapshot/`（9,642 文件 / 176.6MB）、EKA2L1.log、logcat、设备/包信息等；哈希与可读性见 `<会话>/docs/BASELINE.md`。
- **最终工作区状态**：相对 HEAD **42 个文件已修改、+3343/-429 行；4 项未跟踪**（diagnostics.h/cpp、`ldd/{include,src}/secenv/`）；**均未提交**（本轮按要求不 git commit）。`TASK27_DIAG_ENABLED=false`（诊断默认关闭）。这是交付风险之一：最终 APK 与工作区改动未固化到 commit。

### 2.3 用户验收口径（含范围调整）

1. 先遍历功能表全部软件、逐个「进入 → 退出」，记录会卡死的软件；**全部记录完再修复**；不得边测边修。
2. 卡死定义：画面/按键无响应、进不去也退不出、只能重启；进程崩溃回 Android 桌面、必须重启 App 也纳入卡死。仅提示无网络/打不开/报错但界面和按键仍可返回的，不算卡死，但必须记录现象。
3. 开机时间：每次启动/重启不再弹出日期/时间设置；N86 时间显示正确、保持并正常走时、与手机时间偏差合理（不仅“不弹窗”）。
4. 真实在用项目：不得破坏现有固件/数据；不得卸载、清数据、重装固件；改动前记录基线并备份。
5. 用户操作使用 Chrome MCP 真实点击；AI 团队在真机上的遍历/复测使用真实触摸/按键操作，不使用 EKA2L1 控制 API 代替界面操作。
6. **范围调整（重要）**：用户 02:28 给时间盒（24/28 最多再 20 分钟，收不了列未解决；立刻做时间问题），03:23 要求停止在根因归属上打转、如实收口，04:53 确认按“已修 8 项、未解决/部分 5 项、19 项未复测如实记录”的收口口径。据此 `docs/ACCEPTANCE.md` AC-7 与 `docs/TESTS.md` TC-7 于 04:53:54 同步为“8 通过/5 遗留、不得按 13/13 判通过”；**AC-8/TC-8 时间验收保持严格未放宽**。调整记录见 `docs/HANDOFF.md`、`report/REVIEW-5.md`、`report/FINAL.md`。按调整前 AC-7 的 13/13 标准，本次仍不通过。

## 3. 测试过程与时间线

| 时间 | 事件 |
| --- | --- |
| 20:46 | Chrome MCP 在 8787 新建 EKA2L1 工作区会话 `task-27-20261219-204602`；模型配成三角色 `shangtang/deepseek-flash`（界面 + state.json 核对）。 |
| 21:00 | 用户消息（非技术口吻）：N86 功能表逐个软件进入退出很多卡死，先全量遍历记录再修；每次开机弹出时间设置（默认 09:00，背景功能表）。 |
| 21:01–21:03 | PM 自动调 `/plan`；产出 REQUIREMENT/ACCEPTANCE/HANDOFF/TESTS（AC-1..AC-10、TC-1..TC-10）；21:03:21 停下等审核。 |
| 21:06–21:07 | 用户确认文档，补充“先遍历再修、第 1 步只遍历、完成后发我确认”；说明卡死判定，并提示 N86 时间 17:21 vs 手机 21:02 要检查走时。PM 提交 5 步执行清单：①基线+全量遍历记录 ②根因+卡死修复 ③时间修复 ④重建安装+复测 ⑤最终报告。 |
| 21:07–21:19 | 第 1 步 dev（首轮）：基线备份完成；打开词典成功；误用 Android 返回键退出手机壳；重新进入 N86 时抓到「日期 02/01/2010」→「时间 09:00」向导。 |
| 21:19:59 | 用户补充“进入 N86 用应用列表右上角手机图标；不要用 Android 返回键；应用列表 14 个+滚动更多”后，PM 停掉运行中的 dev、重派第 1 步（dev 会话轮换）；遍历从 21:20 重来。 |
| 21:20–22:00 | 第 1 步 dev（第二轮）：确认功能表 19 行 55 项（第 19 行仅帮助）；逐项遍历；遭遇 10 个崩溃、3 个界面无响应、19 个非卡死异常；每次崩溃/卡死 force-stop 重启、重进手机、确认日期/时间向导后继续；截图/日志/片段落盘。 |
| 22:00–00:24 | 逐项完成 55 项；构建 19 行清单；5 张缩略总览、228 张截图、13 份日志片段；清理临时脚本；`git diff` 哈希与基线一致（遍历阶段未改源码）。 |
| 00:15–00:22 | 产出 `docs/BASELINE.md`、`docs/TRAVERSAL.md`（55 项+汇总）、`report/REPORT-1.md`、`report/{TRAVERSAL,BASELINE}.md`。 |
| 00:24:40–00:27:05 | PM 检查；`REVIEW-1.md` 通过；00:27:46 第 1 步完成。统计：正常 23、非卡死异常 19、卡死 13。 |
| 00:27:59 | PM 向用户汇报并明确“先交你确认，确认后再派第 2 步”。随后框架检测 PM 未派活，发出“框架再催一次（第 1/2 次）”。 |
| 00:29:03 | **PM 在用户尚未确认时派发第 2 步**（根因+13 项卡死修复+构建+复测）；00:30:13 开发上下文压缩（287,979 tokens → 阈值 150,000）。 |
| 00:33–00:34 | 用户确认 55 项与 13 项卡死分类；要求 19 项非卡死异常逐项归因并在报告列状态、时间验收含“正确走时”、不要打断第 2 步；PM 更新 REQUIREMENT/ACCEPTANCE/TESTS/HANDOFF，未打断第 2 步。 |
| 00:42–00:46 | 开发发现**设备安装 APK 不含当前全部源码改动**；按当前源码 `assembleRelease`（1m26s）+ debug 证书签名 + `adb install -r`（00:46:24 成功，保留数据）。 |
| 00:47–00:50 | 用当前源码 APK 复测：电子邮件…仍崩溃（SIGABRT length_error）；07 互联网收音机复现，崩溃栈变为 `property::cancel`（与旧 APK 的 `kernel_obj::destroy` 不同）。 |
| 00:56–01:25 | 开发做根因分析与诊断构建：临时开启 `TASK27_DIAG_ENABLED`、加调试输出；定位到 45 蓝牙=Android 输入弹窗取消未完成导致 guest 请求悬挂；28 许可证=缺 `secenv` LDD 导致 RightsServer 循环；FM 收音机=RadioServer/VisualRadio 停住；length_error 候选=e32img 头/读取未校验；07=属性/订阅生命周期。 |
| 01:25–02:05 | 修复补丁实施：e32img 校验、property/delete_prop 生命周期、stub LDD do_request 完成、新增 `secenv` LDD、Emulator 输入弹窗取消处理；02:05 构建成功（10m32s）。 |
| 02:06:07 | 修复集 APK（SHA-256 `0c16d8d9...edaae24c`）覆盖安装；开始 13 项逐项真机复测（`report/verify/`）。 |
| 02:09–02:17 | 复测：53 设置通过、07 互联网收音机通过；09 不再宿主崩溃但退出路径待查；24/28/45 复测仍失败；38/45 等继续核查。 |
| 02:28 | 用户时间盒/优先级：先完成剩余复测；24/28 最多再 20 分钟，收不了如实列未解决；立刻做第 3 步时间问题；最终报告逐项列已修/未修，不许虚报。 |
| 02:32 | PM 停掉当前开发、替换第 2 步任务书；新 dev 会话（seq 2）复测 29/31/38/43/46/47/49，确认 09 退出死锁、38 guest 崩溃、45/24/28 未解决；产出 `ROOTCAUSE.md`、`REPORT-2.md`。 |
| 03:23 | 用户再次要求停止在“哪一行修好 length_error”上打转，按已知结果如实收口并立刻做时间问题；PM 停 dev、换新 dev（seq 3）只写报告；03:27 `ROOTCAUSE.md`（19KB，修复集+证据口径）、`REPORT-2.md`；03:30 `REVIEW-2.md` 因 AC-7 不通过。 |
| 03:32 | 框架“打回修复（第 1 次）”：PM 指令转为修复开机时间；新 dev（seq 3 继续）定位 startup.exe 首启向导与时区偏移。 |
| 03:44–03:59 | 时间修改：`epoc.cpp` 跳过 startup.exe、`init.cpp` 用宿主时区偏移、`svc.cpp` 处理 set_utc；03:57 构建成功（11m28s）并安装；04:00 冷启动无弹窗但 04:02 状态栏跳到 UTC 20:02（guest offset 写回 0 导致）。 |
| 04:04–04:16 | 撤回 guest offset 写回、改“宿主 UTC 偏移为权威”；04:16 构建成功（11m45s），04:16:33 安装最终 APK `4251...`。 |
| 04:17–04:23 | 3 次冷启动验证通过：无日期/时间弹窗，状态栏 04:17→04:18、04:19→04:21、04:22→04:23 与宿主一致并走时；待机日期 `12/20/2026 Sun`；抽查 07/29/53。 |
| 04:30–04:42 | `REPORT-3.md`；`REVIEW-3.md` 因 AC-7 仍不通过；`FINAL.md`/`REPORT-4.md`；`REVIEW-4.md` 仍不通过；打回达到上限 3 次，框架触发反思（capReflections=1）。 |
| 04:42 | **框架以“用户口吻”注入反思消息**（`chat.jsonl` role=user、injected=true，非真实用户输入）：“试了 3 次都不行…是不是方向有问题…反思一下，输出新方案，换新开发会话再试一次。” |
| 04:45 | PM 反思结论：根因是**流程/验收口径错位**——用户已接受 8/5，但清单第 2 步仍以 AC-7（13/13）验收，必然每轮失败；重排清单为 3 步：第 2 步验收改 AC-5/AC-10（8 通过/5 遗留如实收口），第 3 步最终 APK 回归/时间/数据（AC-6/8/9）；不再修 5 项。 |
| 04:53 | 用户提醒：清单已改但 AC-7/TC-7 仍写 13/13，独立测试会再失败；PM 于 04:53:54 同步 AC-7/TC-7 为“8 通过/5 遗留、不得按 13/13 判通过”，AC-8/TC-8 保持严格。 |
| 04:59 | 用户要求停止在待机/虚拟键盘上耗时；PM 停 dev、换新 dev（seq 5）只做文档收口；05:01 FINAL 补充 AC/TC 调整说明；05:02 `REPORT-5.md`；05:03 `REVIEW-5.md` 通过；第 2 步完成（2/3）。 |
| 05:04 | 派第 3 步（最终 APK 只读核对、时间/数据保护）；05:06 `REPORT-6.md`、FINAL 更新；05:08 `REVIEW-6.md` 通过（3/3）；独立测试开始。 |
| 05:15–05:19 | 测试角色查看截图/证据、实测 1 次冷启动（`report/shots/cold_start_check.png`，05:15 无弹窗，状态栏 05:15 与设备一致）；05:18 `TEST-1.md` 通过；05:19:26 交付完成；05:20:36 PM 最终汇报（`status=delivered`）。 |
| 05:23–05:35 | **用户侧独立复验**（本报告 §7）：2 次冷启动、07/29/53/49/31 进入退出、24/28 仍卡死确认、数据/固件与 APK 核对；设备最终停在功能表。 |

> 过程观察与框架问题详见第 8 节；完整逐项证据见第 5 节与 `<会话>/docs/TRAVERSAL.md`、`report/FINAL.md`。

## 4. 全量遍历结果（第 1 步）

- 入口：EKA2L1 应用列表右上角「手机」图标（约 920,125）→ 启动 N86 手机壳；重启后同入口；每次重启均弹出「日期」→「时间」向导（时间修复前）。
- 功能表：3 列网格，**19 行**：第 1–18 行每行 3 项，第 19 行仅中列「帮助」，合计 **55 项**；应用列表 14 项全部包含在内。
- 操作：虚拟方向键移动高亮，中键「打开」进入；退出用软件自身返回项/屏幕右下软键（不使用 Android 返回键；Android 返回键会退出手机壳，不记为软件退出）。
- 结果：**正常 23 项、非卡死异常 19 项、卡死 13 项**。总表与逐项证据见 `<会话>/docs/TRAVERSAL.md` 与 `<会话>/report/traversal/`。

### 4.1 卡死清单（13 项，均必须重启 App/模拟器）

| # | 位置 | 软件 | 类型 | 现象 | 关键证据（`<会话>/report/traversal/`） |
| --- | --- | --- | --- | --- | --- |
| 7 | 3/1 | 互联网收音机（互联网收…） | 崩溃 | 进入「重要说明」；按右下「退出」时 EKA2L1 SIGSEGV（旧 APK 栈 `kernel_obj::destroy`；当前源码 `property::cancel`） | `screens/07_internet_radio_in.png`、`07_internet_radio_out.png`；`logs/logcat_crash_07_internet_radio.txt`、`logs/snippet_07_internet_radio.txt` |
| 9 | 3/3 | 电子邮件… | 崩溃 | 打开「电邮服务」空白页；按右下退出后 SIGABRT（`std::length_error: vector`） | `screens/09_email_in.png`、`09_email_out.png`；`logs/logcat_crash_09_email.txt` |
| 24 | 8/3 | 调频收音机 | 界面卡死 | 打开后界面/软键/方向键/退出均无响应，时钟停 17:15；RadioServer op=53 parked | `screens/24_fm_radio_in.png`、`24_fm_radio_frozen_after_wait.png`、`24_fm_radio_keytest.png`、`24_fm_radio_exit_retry.png`；`logs/eka2l1_freeze_24_fm_radio.log` |
| 28 | 10/1 | 许可证 | 启动挂起 | 标题变「许可证」但停在网格；按键/退出无响应；RightsServer 反复加载/被杀 | `screens/28_license_in.png`、`28_license_wait10.png`、`28_license_keytest.png`；`logs/eka2l1_freeze_28_license.log` |
| 29 | 10/2 | 标记 | 崩溃 | 按打开即 SIGABRT（`std::length_error: vector`）回桌面 | `screens/29_mark_pre.png`、`29_mark_in.png`；`logs/logcat_crash_29_mark.txt` |
| 31 | 11/1 | 多媒体资料 | 崩溃 | 打开后按右下退出即 SIGABRT（`std::length_error: vector`） | `screens/31_multimedia_in.png`、`31_multimedia_out.png`；`logs/logcat_crash_31_multimedia.txt` |
| 38 | 13/2 | 同步 | 崩溃 | 按打开即 SIGABRT（`std::length_error: vector`） | `screens/38_sync_pre.png`、`38_sync_in.png`；`logs/logcat_crash_38_sync.txt` |
| 43 | 15/1 | RealPlayer | 崩溃 | 按打开即 SIGABRT（`std::length_error: vector`） | `screens/43_realplayer_pre.png`、`43_realplayer_in.png`；`logs/logcat_crash_43_realplayer.txt` |
| 45 | 15/3 | 蓝牙 | 界面/输入卡死 | 打开出现 Android「输入文本」弹窗；关闭弹窗后蓝牙页软键空白、左右软键/D-pad 均无响应；时钟仍在走、宿主存活 | `screens/45_bluetooth_in.png`、`45_bluetooth_out.png`、`45_bluetooth_keytest.png`；`logs/eka2l1_freeze_45_bluetooth.log` |
| 46 | 16/1 | 单键拨号 | 崩溃 | 按打开即 SIGABRT（`std::length_error: vector`） | `screens/46_speed_dial_pre.png`、`46_speed_dial_in.png`；`logs/logcat_crash_46_speed_dial.txt` |
| 47 | 16/2 | 记事本 | 崩溃 | 按打开即 SIGABRT（`std::length_error: vector`） | `screens/47_notes_pre.png`、`47_notes_in.png`；`logs/logcat_crash_47_notes.txt` |
| 49 | 17/1 | 计算器 | 崩溃 | 按打开即 SIGABRT（`std::length_error: vector`） | `screens/49_calculator_pre.png`、`49_calculator_in.png`；`logs/logcat_crash_49_calculator.txt` |
| 53 | 18/2 | 设置 | 崩溃 | 按打开即 SIGABRT（`std::length_error: vector`） | `screens/53_settings_pre.png`、`53_settings_in.png`；`logs/logcat_crash_53_settings.txt` |

崩溃线程：09/31 为 `Thread-4`；29/38/43/46/47/49/53 为 `RxCachedThreadS`；07 为 `Thread-4`。09/29/31/38/43/46/47/49/53 均为 `SIGABRT` + `terminating due to uncaught exception of type std::length_error: vector`。

### 4.2 非卡死异常（19 项，需归因并在最终报告列状态）

- 打开无界面变化/停留功能表、按键仍可操作（12）：商店 #2、My Nokia #5、照片 #12、播客 #16、播放器 #18、USB #19、信息播报 #20、Ovi 音乐 #23、按键通话 #26、声控命令 #33、网络 #42、留言信箱 #52。
- 转圈后未进入、随后回功能表（2）：在线共享 #6（约 20s）、设置向导 #15（约 12s）。
- 有提示/弹窗但可退出（4）：词典（灰）#3（仅英语提示）、搜索 #8（Android 输入文本弹窗，右键两次可退出）、地图 #10（黑屏空白，右键可退出）、GPS 数据 #30（正在搜寻 GPS 设备提示）。
- 词典（红）#27：提示「词典的内容不存在 安装词汇数据库」，右键后退到待机主屏（未回功能表、未崩溃；本轮因待机界面异常而重启）。

> 以上 19 项在最新 APK 上**均未复测**；最终报告按“未复测/未修复”如实列明（§5.4、§9.1）。

### 4.3 正常（23 项）

软件更新 #1、手机设置 #4、Adobe Reader #11、Quickoffice #13、Zip 管理器 #14、视频中心 #17、三维铃声 #21、语音 #22、手机转移 #25、Demo #32、程序管理 #34、文件管理 #35、连接管理 #36、设备管理 #37、通讯记录 #39、名片夹 #40、单位换算 #41、关于本产品 #44、时钟 #48、日历 #50、情景模式 #51、录音器 #54、帮助 #55。

## 5. 根因与修复（第 2 步）

> 依据：`<会话>/docs/ROOTCAUSE.md`、`report/REPORT-2.md`、`report/REPORT-3.md`、`report/FINAL.md`、`report/verify/`、`report/time_verify/`、源码 diff。**本轮只能确定“修复集 + 复测证据”，不能证明 length_error 由单一改动/单行修复**；ROOTCAUSE.md 已如实采用该口径。

### 5.1 构建、安装与版本

| 版本 | 用途 | 构建 | 安装 | SHA-256 | 证据 |
| --- | --- | --- | --- | --- | --- |
| 旧 APK（2026-12-17 19:24） | 用户最初观察的基线；不含全部工作区改动 | — | 19:39:23 | — | `baseline/package_dump.txt` |
| 修复集 APK | 13 项卡死复测（`report/verify/`） | 02:05:53，`BUILD SUCCESSFUL 10m32s` | 02:06:07 | `0c16d8d9282644a8d875aa4e2487f10064b78bfd94f7748e608db4e8edaae24c` | `report/build_fixes.log`、`verify/apk_sha256.txt`、`REPORT-2.md` |
| 时间中间构建 | 验证 guest offset 写回方向（已撤回） | 03:57:30，11m28s | 03:59:32 | — | `report/build_time.log`、`REPORT-3.md` |
| **最终 APK** | 时间修复 + 最终交付 | 04:16:15，`BUILD SUCCESSFUL 11m45s` | 04:16:33 | `4251581322c3780a2d2d4602aa5c3bfae540cf8d3b3e6b62d6dd2d5152c423e6` | `report/build_time2.log`、`time_apk_sha256.txt`、`time_install.txt` |

- 两次安装均为 `adb -s 9efe83aa install -r`，未卸载/未清数据；最终 `versionCode=12`/`versionName=0.1.0`，`firstInstallTime=2026-11-14 19:27:21` 未变；APK 使用与基线相同的 Debug 证书。
- 证据版本边界：13 项逐项复测证据来自修复集 APK；最终 APK 只抽查 07/29/53（团队+测试+lead）以及 lead 追加的 49/31；**43/46/47 未在最终 APK 重跑**（仅修复集 APK 通过）。19 项非卡死异常全程未在最终 APK 复测。

### 5.2 13 项卡死逐项结果

| # | 软件 | 根因/修复（修复集） | 最终真机结果 | 证据 |
| --- | --- | --- | --- | --- |
| 07 | 互联网收音机 | `property_reference` 在 `delete_prop` 析构属性后仍取消/解引用（UAF）；改 `property.h/cpp` 删除标记/引用计数/先 cancel 后释放，`kernel.cpp` 跳过已删属性，`svc.cpp` 先校验再删 | **通过**：进入“重要说明”，右下退出回功能表，无崩溃 | `verify/07_internet_radio_*`、`time_verify/spot07_*`、`lead-final/07-*` |
| 09 | 电子邮件… | 宿主 `std::length_error`（E32 加载/同步 IPC 修复集）已消除；退出路径服务链死锁未修 | **未通过/部分**：不再宿主崩溃；能进电邮服务；`选项→退出` 后空白、全线程等待（watchdog `waiting=44`）；`隐藏`只回待机 | `verify/09_email_in/out`、`09_email_retest_*`、`09_email_retest_deadlock.txt` |
| 24 | 调频收音机 | RadioServer 的 op=53 被 parked；无 FM 驱动/HLE/音频路由；LDD do_request 补全与 secenv 均未解决 | **未通过**：仍停在收音机界面，退出无响应；lead 最终 APK 复现（`lead-final/24-in/out` 相同） | `verify/24_fm_radio_*`、`lead-final/24-*` |
| 28 | 许可证 | RightsServer 在 `drmbb5keystorage.dll+0x1991` 触发 `USER 130` panic；FileServer opcode 0x10 返回 AccessDenied；缺 DRM keystorage/安全文件语义；secenv stub 不足 | **未通过**：停在「许可证」网格/无响应；lead 最终 APK 复现（`lead-final/28-in/out` 相同） | `verify/28_license_*`、`lead-final/28-*` |
| 29 | 标记 | 同 `std::length_error` 修复集（e32img 校验 + SVC 异常边界）；ROOTCAUSE 未定单行 | **通过**：进入“标记 / 没有标记”，退出回功能表 | `verify/29_mark_*`、`time_verify/spot29_*`、`lead-final/29-*` |
| 31 | 多媒体资料 | 同 `std::length_error` 修复集 | **通过**：进入文件夹列表，退出回功能表；**lead 最终 APK 复验通过** | `verify/31_multimedia_*`、`lead-final/31-*` |
| 38 | 同步 | 宿主 `std::length_error` 已消除；guest `SyncMLClientAPI.dll+0x1464` 自身访问违规（KERN-EXEC 3）退出，未进同步界面 | **未通过/部分**：宿主不再崩溃、停在功能表/可继续操作；应用自身崩溃 | `verify/38_sync2_*`、`38_sync2_eka.log` |
| 43 | RealPlayer | 同 `std::length_error` 修复集 | **通过**：进入 RealPlayer，退出回功能表（修复集 APK；最终 APK 未重跑） | `verify/43_realplayer_*` |
| 45 | 蓝牙 | Android 输入弹窗取消/外部关闭会绕过 guest 输入完成；补 `Emulator.java` 取消/关闭提交；但仍服务链死锁 | **未通过**：弹窗取消/确定后蓝牙页输入框、软键无响应；`watchdog ready_or_run=0` | `verify/45_bluetooth_retest2_*`、`45_bluetooth_retest2_deadlock.txt` |
| 46 | 单键拨号 | 同 `std::length_error` 修复集 | **通过**：进入拨号列表，退出回功能表（修复集 APK；最终 APK 未重跑） | `verify/46_speed_dial_*` |
| 47 | 记事本 | 同 `std::length_error` 修复集 | **通过**：进入记事本，退出回功能表（修复集 APK；最终 APK 未重跑） | `verify/47_notes_*` |
| 49 | 计算器 | 同 `std::length_error` 修复集 | **通过**：进入计算器，退出回功能表；**lead 最终 APK 复验通过** | `verify/49_calculator_*`、`lead-final/49-*` |
| 53 | 设置 | 同 `std::length_error` 修复集 | **通过**：进入设置，退出回功能表；lead 最终 APK 复验 `53-out` 为功能表；团队曾观察到退出落点为待机，无卡死 | `verify/53_settings_*`、`time_verify/spot53_*`、`lead-final/53-*` |

统计：**通过 8、部分 1（38）、未解决 4（09/24/28/45）**。按用户确认的收口口径记为“通过 8、未通过/部分 5”。

### 5.3 根因归类汇总

- **宿主 `std::length_error: vector`（09/29/31/38/43/46/47/49/53，9 项）**：修复集含 `src/emu/loader/src/e32img.cpp` 头字段清零/短读校验/压缩尺寸与 512MB 上限、`src/emu/kernel/src/libmanager.cpp` SVC 异常边界（catch + unlock + 重抛）、`svc.cpp` 等诊断。旧崩溃在 `session_send_sync` SVC 内抛出；加载/同步路径中的 E32 解析是主要候选，但未能证明“某一行/单一改动”修复。**结果：修复集 APK 上 9 项均不再出现宿主 length_error 崩溃；其中 8 项功能正常，38 转为 guest 自身崩溃，09 转为退出死锁。**
- **属性/订阅生命周期（07）**：已修复并通过。
- **Android 输入弹窗（45）**：已尝试 `Emulator.java` 取消/关闭时提交空输入，仍死锁；根因在更深的服务链/输入 FEP，未解决。
- **FM 收音机（24）**：缺 RadioServer/FM LDD/音频路由语义；未解决。
- **DRM 许可证（28）**：缺 secenv/keystorage/DRM 语义；加上 stub 后 RightsServer 仍 USER 130；未解决。
- **09/45 的共同死锁类**：`!BackupServer`/`!ecomserver`/`CdlServer` 等互相等待，watchdog 显示全部线程阻塞；未定位到可安全修复点。
- **38 guest 崩溃**：宿主不再崩溃，但 `SyncMLClientAPI.dll` 自身访问违规；属 guest 侧兼容问题，未解决。

### 5.4 19 项非卡死异常

- 已逐项归因（`docs/ROOTCAUSE.md` §19 项表、`report/FINAL.md` §4）：主要包括在线服务/网络依赖（商店、Ovi 音乐、在线共享、信息播报、网络、留言信箱等）、缺硬件/服务（GPS 数据、声控命令、按键通话、USB 等）、功能未实现/固件内容限制（照片、播客、播放器、设置向导、词典等）、以及输入弹窗/待机界面等原有异常。
- **状态：均未在最新 APK 上复测；未改、未验证，不算已修复。** 搜索与蓝牙共享 Android 输入弹窗路径，`Emulator.java` 有改动，但搜索未复测，不宣称改进。

### 5.5 开机日期/时间问题：根因与修复

**修复前**（`report/time_before_*`、`lead-notes.md`）：每次冷启动先弹「日期 02/01/2010」→「时间 09:00」，确认后 guest 以 09:00 为基准（03:38 设 09:00，03:39 显示 17:01，03:42 显示 17:04，即正常走时但基准被向导覆盖）；并曾观察到 17:xx / 22:53 与手机不一致。

**根因**：

1. **首次启动向导每次运行**：`PHONE_BOOT_PLAN` 中 `startup.exe`（首次使用日期/时间向导）排在 `menu2.exe` 之前；旧跳过条件 `phone_boot_shell_is_up()` 在 startup 时永远为 false，所以每次启动都进入 startup.exe 并弹日期/时间向导（还会卡在 `CdlServer op3`）。修复：`src/emu/system/src/epoc.cpp` 在原生电话启动路径**无条件跳过 startup.exe**，日志 `[phone] skipping first-use startup component: using host clock`；sysap/menu2 正常启动。
2. **时区偏移硬编码**：`src/emu/services/src/init.cpp` 的 `locale.universal_time_offset_` 原为 -14400（-4h），与设备 Asia/Shanghai +8h 不符。修复：改为 `common::get_current_utc_offset()`（并 include `<common/time.h>`）。
3. **guest 写回 offset 覆盖宿主时区**：中间构建尝试在 `set_utc_time_and_offset` 应用 guest 传入 offset，实测状态栏从本地 04:00 跳到 UTC 20:02；最终撤回写入，保持**宿主 UTC 偏移为权威**、不采用 guest 的 0 偏移；保留 `mode & time_set_time` 设置时钟并加空指针校验/注释（`svc.cpp`）；临时 `kernel set_utc_offset` 接口已撤回。

**验证**（最终 APK，`report/time_verify/` + `report/shots/` + lead）：

- 团队 3 次冷启动：R1 宿主 04:17:48→04:18:54，状态栏 04:17→04:18；R2 04:19:55→04:21:01，04:19→04:21；R3 04:22:09→04:23:15，04:22→04:23；**均无日期/时间弹窗，直接进功能表**；日志含跳过 startup；待机日期 `12/20/2026 Sun`、时间 04:29 与宿主一致。
- 独立测试 1 次冷启动（05:15）直接进功能表、时间 05:15 一致。
- lead 2 次冷启动（§7.1）：05:23:29→画面 05:23；05:24:35→05:24；05:27:39 / 05:28:45→05:28；均无弹窗并走时。
- 未验证项：手动在设置中改时间/时区、长时间（小时级）走时、非 Asia/Shanghai 时区、其他固件；不宣称覆盖。

### 5.6 修复归因的诚实边界

- 09/29/31/38/43/46/47/49/53 的宿主 `length_error` 不再出现，但无法证明是哪一行改动消除；按“修复集 + 复测证据”记录，不编造单一根因。
- 修复集还包含前序工作区已有的 31 项未提交改动（字体/FBS/窗口/诊断等），它们与“本轮新修”不能完全剥离；`ROOTCAUSE.md` 已说明。
- 前序源码已有大量调试/实验代码；最终 `TASK27_DIAG_ENABLED=false`，但工作区改动大（+3343/-429）、未提交，这是交付风险。

## 6. 检查、独立测试与交付

### 6.1 执行清单重排与 AC/TC 范围调整

- 原清单 5 步（①基线+遍历 ②根因+卡死修复 ③时间 ④重建安装+复测 ⑤最终报告）。第 1 步完成。
- 第 2 步历经 **REVIEW-2/3/4 三次不通过 + 一次打回上限反思**，原因是其验收仍为 AC-7（13/13），而用户已接受 8 通过/5 遗留；继续改报告/修代码都无法满足。
- **04:42 框架反思（capReflections=1）**后，PM 04:45 认领“流程/验收口径错位”，把清单重排为 **3 步**：
  1. 基线+遍历（已完成）；
  2. **按用户确认口径完成卡死收口与最终报告（8 项通过、5 项遗留如实列明）**，验收 **AC-5/AC-10**；
  3. **最终 APK 真机抽查回归与时间/数据保护核对**，验收 **AC-6/AC-8/AC-9**。
- 04:53 用户提醒“清单改了但 AC-7/TC-7 仍写 13/13，独立测试会失败”；PM 于 04:53:54 同步：
  - **AC-7**：保留 13 项清单，记录“通过 8 项、未通过/部分 5 项”；未解决 5 项逐项如实列遗留；不得写成已修复或宣称 13 项全部通过；其余软件抽检/回归无新增卡死。
  - **TC-7**：标题改“用户确认后的收口范围”，预期 8 项通过、5 项遗留；加“范围调整说明：不得再按 13/13 全部通过判定”。
  - **AC-8/TC-8 保持严格**：3 次重启不弹日期/时间 + 时间正确、持续走时、偏差合理。
- 这次调整是**用户确认后的范围调整**，不是“未改验收就通过”：调整前 AC-7 不通过，调整后按 8/5 口径通过；原文与依据保留在 `docs/ACCEPTANCE.md`、`docs/TESTS.md`、`docs/HANDOFF.md`、`report/REVIEW-5.md`、`report/FINAL.md`。**按原 13/13 标准，本次仍不通过。**

### 6.2 检查/测试/交付结果

| 阶段 | 结果 | 证据 |
| --- | --- | --- |
| 第 1 步检查 | **通过** | `report/REVIEW-1.md`（00:27:05） |
| 第 2 步检查（第 2/3/4 次） | **不通过**（AC-7 13/13 未达；时间/报告本身通过） | `REVIEW-2.md`（03:30）、`REVIEW-3.md`（04:33）、`REVIEW-4.md`（04:40） |
| 反思 | capReflections=1；04:42 以用户口吻注入；PM 04:45 重排清单 | `chat.jsonl` 04:42:02 `role=user, injected=true`；`REVIEW-4.md` 决策依据；`docs/HANDOFF.md` |
| 第 2 步检查（第 5 次） | **通过**（AC-5/AC-10） | `REVIEW-5.md`（05:03:39）；第 2 步完成 |
| 第 3 步检查（第 6 次） | **通过**（AC-6/AC-8/AC-9） | `REVIEW-6.md`（05:08:52）；第 3 步完成 3/3 |
| 独立测试 | **通过**（TC-1~TC-10，按调整后 TC-7；TC-8 严格） | `report/TEST-1.md`（05:18:34，`CHECK: PASS`）；测试只写报告，未改源码/文档 |
| 交付 | **完成** 05:19:26；PM 05:20:36 汇报 | `report/DELIVERY.md`；`report/FINAL.md`；`state.status=delivered` |

- 独立测试核对重点：TC-1 基线/备份可读；TC-2 55 项；TC-3 遍历阶段未改代码（哈希/mtime）；TC-4 13 项证据；TC-5 根因/19 项归因；TC-6 最终 APK/安装/冷启动；TC-7 8 通过/5 遗留（实看截图/日志，31/43/46/47/49 用修复集 APK 证据、最终 APK 只抽查 07/29/53）；TC-8 3 次冷启动逐张核对 + 05:15 额外冷启动；TC-9 固件 SHA/数据/firstInstallTime；TC-10 FINAL 完整性（55/13/19 行）。
- **最终交付物**：`report/FINAL.md`（最终报告）、`docs/ROOTCAUSE.md`、`report/REPORT-2/3/5/6.md`、`REVIEW-1..6.md`、`TEST-1.md`、`DELIVERY.md`、`report/time_verify/`、`report/verify/`、`report/shots/`。

### 6.3 用户侧对交付的接受情况

- 用户（lead 作为 simple-ai-team 用户）在 02:28/03:23 接受“24/28 可列未解决、优先时间、如实报告”；在 04:53 明确提醒按“8 通过/5 遗留”同步 AC/TESTS。最终按该口径交付。
- **真实用户（本报告读者）需要知道**：8/13 卡死修复 + 时间修复是实际结果；5 项未解决、19 项未复测；原 13/13 验收未达。若要求全部 13 项，需要继续开发（见 §9.2）。

## 7. 用户侧真机复验

> lead 在 AI 团队交付后，用 `adb` 真实触摸/按键与截屏独立复验；证据在 `docs/evidence/eka2l1-20261219/lead-final/`。设备最终停在功能表（`restored-menu.png`），未清数据/未卸载。

### 7.1 时间（最终 APK，05:23–05:28）

| 冷启动 | 宿主时间（CST） | 截图状态栏 | 日期/时间向导 | 结果 |
| --- | --- | --- | --- | --- |
| 1 | 05:23:29 | 05:23（`c1-t1.png`） | 无 | 直接进功能表 |
| 1（1 分 6 秒后） | 05:24:35 | 05:24（`c1-t2.png`） | 无 | 正常走时 |
| 2 | 05:28:45 | 05:28（`c2-t2.png`） | 无 | 直接进功能表、走时 |

- 两次 `am force-stop` + `monkey` 冷启动均无「日期 02/01/2010」「时间 09:00」；guest 本地时间与手机一致（取整到分钟）；加上团队 3 次、独立测试 1 次，共 6 次冷启动证据均无向导。
- lead 复验中打开 31/49/07/29/53 时状态栏分别 05:30/05:29/05:35 等，与宿主一致；`53-out.png` 为功能表、05:35。
- 未做手动设置时间/时区、跨时区、小时级走时；见 §9.3。

### 7.2 通过项抽查（最终 APK）

| 软件 | 进入 | 退出 | 结果 | lead 证据 |
| --- | --- | --- | --- | --- |
| 07 互联网收音机 | “重要说明” | 右下退出→功能表 | 通过 | `lead-final/07-selected/in/out.png` |
| 29 标记 | “标记 / 没有标记” | 右下退出→功能表 | 通过 | `lead-final/29-selected/in/out.png` |
| 53 设置 | 设置列表 | 右下退出→功能表 | 通过（团队曾见退出到待机，无卡死） | `lead-final/53-selected/in/out.png` |
| 49 计算器 | 计算器界面 | 右下退出→功能表 | 通过（最终 APK 新验证） | `lead-final/49-in/out.png` |
| 31 多媒体资料 | 文件夹列表（图像/视频/歌曲/声音/流媒体） | 右下退出→功能表 | 通过（最终 APK 新验证） | `lead-final/31-in/out.png` |

- 07/29/53 与团队 `spot07/29/53` 一致；49/31 在最终 APK 上新增验证通过。43/46/47 仅在修复集 APK 上通过，最终 APK 未重跑（证据边界）。
- 均无宿主崩溃、无新卡死；退出均回功能表（lead 本次 5 项均回功能表；53 团队观察到待机落点，属应用退出行为）。

### 7.3 未解决项复验（最终 APK）

| 软件 | lead 操作 | 结果 | 证据 |
| --- | --- | --- | --- |
| 24 调频收音机 | 打开，等 7s，按右下退出 | 仍停在收音机界面；退出后画面完全相同；无响应 | `lead-final/24-selected/in/out.png`（in/out 均 58,255B 相同） |
| 28 许可证 | 打开，等 8s，按右下退出 | 标题「许可证」叠在功能表网格、无响应；in/out 相同 | `lead-final/28-in/out.png`（均 98,658B 相同） |
| 09 电子邮件 | 团队证据：进入电邮服务、`选项→退出` | 退出后空白、全线程等待；`隐藏`只回待机 | `verify/09_email_retest_*`、`09_email_retest_deadlock.txt` |
| 38 同步 | 团队证据：打开 | 宿主不崩溃，guest `SyncMLClientAPI.dll+0x1464` KERN-EXEC 3，未进界面 | `verify/38_sync2_*`、`38_sync2_eka.log` |
| 45 蓝牙 | 团队证据：打开→输入弹窗取消/确定 | 蓝牙页输入框/软键无响应；服务链互锁 | `verify/45_bluetooth_retest2_*`、`45_bluetooth_retest2_deadlock.txt` |

- 24/28 是 lead 在最终 APK 上直接复现的未解决项；09/38/45 由团队在修复集 APK 上复测并保留失败证据（最终 APK 未重跑，但代码/时间修复未针对这三项，风险低）。
- 24/28 卡死后需 force-stop 重启；lead 已恢复并停在功能表。

### 7.4 APK/数据/固件/工作区

- 最终 APK SHA-256 = `4251581322c3780a2d2d4602aa5c3bfae540cf8d3b3e6b62d6dd2d5152c423e6`；设备 `lastUpdateTime=2026-12-20 04:16:33`、`versionCode=12`、`versionName=0.1.0`；`firstInstallTime=2026-11-14 19:27:21` 未变（未卸载/重装）。
- `/sdcard/EKA2L1/data/roms/rm-486/SYM.ROM` SHA-256 = `1b2e64be0caa2b5643b07d93f6d286faa8f372a3acf08da9db09eff8fa5fd307`，与基线快照一致。
- `devices.yml` 仍 `RM-486 / epoc93fp2 / Nokia / N00 / machine-uid 536956370 / isolated-drives: false`；`/sdcard/EKA2L1/data` 下 `cache/devices.yml/drives/j2me/roms` 均存在；未执行 uninstall/pm clear/固件替换。
- 工作区：42 files changed、+3343/-429；4 项未跟踪（diagnostics、secenv）；**未提交**；`TASK27_DIAG_ENABLED=false`；基线备份 `baseline/` 未动。
- lead 复验记录：`lead-final/data-integrity.txt`；最终状态 `restored-menu.png`（功能表 05:32）。

### 7.5 19 项非卡死异常

- lead 未逐项重跑（团队也未在最新 APK 复测）；仅确认原遍历记录与归因，状态仍为“未复测/原现象”。搜索/蓝牙共享输入弹窗路径有改动，搜索未验证；不宣称改善。详见 §9.1。

## 8. 过程与框架问题观察

> 用户要求“观察整个运行过程是否存在问题”。以下为实际观察到的问题（EKA2L1 产品缺陷见第 4、5、7 节；此处偏流程/框架/协作）。本轮未修改 simple-ai-team 源码；除特别说明外，均为观察与建议。

### 8.1 框架追问绕过了用户确认节点（需关注）

- 00:27:59 PM 明确说“先把清单和证据交给你确认，确认后我再派第 2 步”。
- 00:27:59 框架判定“PM 这一轮没有派活”，发出“框架再催一次（第 1/2 次）”；00:29:03 PM 随即派发第 2 步（00:29:20 告知用户“已派发第 2 步”）。
- 此时用户尚未回复确认；用户在 00:33:06 才确认。也就是说，**PM 自己设定的“等用户确认”被清单追问机制在 1 次未派活后推翻了**。
- 影响：本轮因遍历已全部完成，未违反“先遍历后修复”；但“第 1 步完成后先给用户确认再修”的约定在机制上无法成立。若用户原本想在确认时改范围/改优先级，会被跳过。
- 建议：框架在 PM 明确表示等待用户确认（或存在“待用户确认”标记）时暂停清单追问；或让 PM 通过显式状态声明“等待用户”而不是靠回调派活。

### 8.2 用户补充信息导致 PM 停止并重派运行中的开发（21:19:59）

- 首轮 dev 已完成基线备份、词典尝试、日期/时间向导取证；用户补充“手机图标入口/不要用 Android 返回键/应用列表 14 个”后，PM 选择停掉运行中的 dev、替换任务书并重派（dev 会话轮换），遍历从 21:20 重来。
- 成本：约 10 分钟进度损失；好处是新任务书补齐了入口/退出方式，减少后续误操作。
- 观察：PM 的“替换执行中任务”是重决策；对于补充说明类用户消息，优先让当前执行完成并追加到下一轮/检查报告可能更省成本。

### 8.3 用户“应用列表 14 个”提示不完整，PM 文档一度写 14 个（已纠正）

- 用户最初只核对了 EKA2L1 应用列表的 14 个；实际功能表滚动为 19 行 55 项。PM 首版文档/任务书写“应用列表 14 个、功能表首屏 12 个”，开发遍历中发现 55 项并按“翻页还有更多也一起算”全部覆盖。
- 00:33 用户确认 55 项；PM 00:34 更新 REQUIREMENT/ACCEPTANCE/TESTS/HANDOFF 为 55 项（应用列表 14 项全部覆盖）。
- 观察：用户口述数字不应作为全量依据；团队以真机滚动证据为准，过程正确；文档一度与事实不一致，需靠检查/用户确认发现。

### 8.4 设备安装 APK 落后于源码（重要背景）

- 设备安装包 2026-12-17 19:24 构建；当前工作区 31 项未提交源码改动（前序 task-27 工作，含诊断/部分修复）未全部进入旧 APK；安装包也未含当前源码的若干 catch/诊断代码。
- 影响：用户观察到的 13 项卡死来自旧 APK；第 2 步先用当前源码重建安装复测，避免了“只改源码不验证”的误判；但前序未构建/未验证的工作也增加了本轮排查成本（当前源码仍复现 09 等崩溃，且 07 崩溃栈与旧 APK 不同）。
- 观察：项目交接时“源码改动”与“设备安装包”不是同一版本，是本次真实测试的主要背景风险；建议后续每次交接明确安装包对应的 commit/diff 状态并保留构建记录。

### 8.5 遍历/测试成本与自动化方式

- 首轮 dev 误以为可直接点图标打开（N86 非触摸，需 D-pad 选中+中键），并误用 Android 返回键；随后摸索出正确入口/退出方式。属正常真机学习成本，但使遍历前 20 分钟效率较低。
- 遍历共 55 项、含 10 个崩溃+3 个界面无响应，每次需 force-stop/重启/重进手机/确认日期时间；总遍历耗时约 3 小时（21:20–00:24）。这是“先全量记录再修复”要求的真实成本。
- 待机主屏点击「功能表」残影会触发界面放大/错位（2 次复现）；开发已避让并重启；最终阶段（04:45–04:59）dev 又在待机/虚拟键盘键位上耗时，PM 04:59 停止并改为仅文档收口。Android 输入文本弹窗在搜索/蓝牙出现；搜索可正常关闭，蓝牙属 45 卡死根因之一。详见 §8.9、§7。

### 8.6 simple-ai-team 运行/框架健康观察

- 全程 Chrome MCP 页面操作、会话创建、模型设置（三角色 `shangtang/deepseek-flash` 回显与 state 一致）、文档、执行清单、检查、独立测试、交付正常；未出现 401、panic、进程崩溃或页面卡死（lead 在 final 阶段运行 `update_goal` 与查日志）。
- PM 文档阶段（21:01–21:03）一次性通过；F18–F20 相关修复在本轮未再复现旧问题。
- 上下文压缩：开发 00:30:13（287,979 tokens）与 04:35:43（260,960 tokens）；PM 04:42 反思前（190,076 tokens）。压缩后均以磁盘文档/证据继续；未丢关键产物，但压缩与长会话显著增加总耗时。
- 检查 6 次、开发会话轮换 5 次、PM 反思 1 次；最终交付。整体框架能收敛，但本轮收敛主要靠“用户时间盒 + 提醒 + 反思 + 清单/AC 重排”，不是一次顺畅通过。

### 8.7 用户时间盒触发多次停/重派（成本与收益）

- 02:28 时间盒 → 02:32 PM 停 dev，换新 dev 收口复测；03:23 再次要求停止根因归属打转 → 03:24 PM 停 dev、换新 dev 仅写报告；04:59 要求停止待机/虚拟键盘耗时 → PM 停 dev、换新 dev（seq 5）仅文档收口；此前 21:19 也停/重派过一次。
- 收益：及时止损、避免在 24/28/45/09/38 和虚拟键盘上无限耗时，保住了时间修复与最终交付；已改源码/构建/证据均保留。成本：每次切换损失部分 dev 上下文/进度（如 03:24 的 ROOTCAUSE 归属调查被截断）；新 dev 需重新读文件/证据。
- 观察：对“长期无进展/方向错误”的自主执行，用户时间盒有效；但 PM “停止并换会话”频繁发生，说明自主循环缺少内置的时间/进展预算（或 PM 未主动设定）。建议框架/PM 在长任务开始即约定阶段时限与“收口条件”，而不是全靠用户打断。

### 8.8 检查连续打回的根因：AC/验收口径未随用户确认同步（本轮最重要流程发现）

- 用户 02:28 已允许 24/28 列未解决、要求如实收口；03:23 又要求停止在根因归属上打转。但执行清单第 2 步的验收仍是 **AC-7（13 项全部通过）**，`ACCEPTANCE.md`/`TESTS.md` 也未改。
- 结果：REVIEW-2（03:30）、REVIEW-3（04:33，尽管时间已修好）、REVIEW-4（04:40，尽管 FINAL 已写完）均必不通过；PM 反复“打回—改报告—再检查”，直到 04:40 打回次数达 3 次触发反思。
- 04:42 框架以用户口吻注入反思后，PM 04:45 才识别根因并重排清单（第 2 步 AC-5/AC-10）；但 PM 只改了 `state.plan`，**没有同步 AC-7/TC-7**。若无人提醒，独立测试按 TESTS 仍会按 13/13 判失败，再次循环。
- 04:53 用户提醒后，PM 04:53:54 同步 AC-7/TC-7；05:03 REVIEW-5 通过；05:08 REVIEW-6 通过；05:18 TEST-1 通过；05:19 交付。
- 结论：**“用户接受部分结果/调整范围”必须原子地同步：执行清单验收 + `ACCEPTANCE.md` + `TESTS.md` + `HANDOFF.md` + 报告口径**；否则必在检查或独立测试处打回。当前框架没有在用户消息/PM 反思后校验这些文档是否一致；PM 提示词也未强制“改范围先改 AC/TESTS 并留痕”。建议：①用户接受部分交付时，PM 必须显式产出范围变更记录并同步 AC/TESTS；②检查/测试前校验计划验收、AC、TC 是否一致（至少警告）；③独立测试前若 TC 预期与已确认范围不一致，先让 PM 对齐，而不是让测试按旧 TC 判失败。
- 同时应强调：这是**范围调整**，不是“删失败项”；调整后报告仍然如实写 5 项遗留、19 项未复测；原 13/13 验收在 §1/§6 明确为不通过。

### 8.9 框架反思消息以“用户口吻”注入

- 04:42:02 `chat.jsonl` 出现 `role=user`、`injected=true` 的消息“怎么回事？试了 3 次都不行，有这么难吗？…是不是你的方向有问题？反思一下，输出一份新的方案。方案写好之后，重新开一个开发会话，再试一次。”
- 该消息**不是真实用户输入**，是框架“打回上限与反思重试”的 `user_cap_reflect.md`；界面按普通用户消息显示。它确实推动 PM 反思并重排清单。
- 风险：真实用户/后续审计可能误以为用户说过“试了 3 次都不行”或接受了某个判断；也可能影响 PM 对用户意图的归因。建议：UI 标注“框架反思（自动注入）”；报告/审计中区分；`chat.jsonl` 已有 `injected=true`，但界面未明显标示。
- 本轮 lead 在 04:53 的提醒是**真实用户补充**，与 04:42 注入消息不同；PM 在 04:45 的“你已明确接受 8/5”是对用户 02:28/03:23 的概括，准确但建议引用原话/记录。

### 8.10 证据版本边界与“最终 APK 抽查”不足

- 13 项复测在主修复集 APK（`0c16...`）上完成；时间修复改了 `epoc.cpp/init.cpp/svc.cpp` 后，最终 APK（`4251...`）只抽查 07/29/53（团队/测试）与 49/31（lead），43/46/47 未重跑；38/09/45/24/28 的失败证据也主要来自修复集 APK（lead 复验 24/28）。
- 19 项非卡死异常在最新 APK 全程未复测；搜索等共享输入弹窗路径改动后未验证，报告如实写“未复测”。
- 这符合本轮“只收口、不重建/不扩大范围”的任务书，但**不是完整回归**；最终交付宣称“8 通过”时，43/46/47 的证据版本边界已在 `FINAL.md` §1/§8 与 `TEST-1.md` 中注明。后续若要求最终 APK 全量回归，需要重跑 13 项 + 19 项。

### 8.11 其他观察

- PM 在 04:45 反思中称“卡住的根本原因是流程方向问题，具体并非 5 个遗留软件太难”；更准确说：**5 项确实未修完（技术阻碍真实），而连续打回的直接原因是验收口径未同步**；两者应分开表述，不宜让读者以为 5 项“其实已解决”。最终报告/测试基本保持了“5 项未解决”的诚实口径。
- 开发在 03:24 被停时，`ROOTCAUSE.md` 尚未完成；新 dev 用 3 分钟从已有证据补写，说明前序证据留档充分；但也显示“根因归属”消耗了过多时间。
- 独立测试角色主要依据既有截图/日志 + 1 次冷启动，未重跑 13 项；在“收口口径+证据边界”下是合理的，但独立测试的“独立复跑”程度有限；TEST-1 已如实写明证据版本边界。
- 交付摘要 `DELIVERY.md` 中“打回次数：0”仅统计最终清单轮次（重排后 rejectCount 清零），**不代表全过程无打回**；实际 REVIEW-2/3/4 不通过、反思 1 次。报告/读者应以 REVIEW 历史为准，建议 DELIVERY 保留历史打回数或注明口径。

### 8.12 交付后发现并修复：跨午夜合并流排序导致 PM 总结“看不见”

- 现象（lead 复核时发现，用户截图）：滚动条已在最底部，但右侧「我发过的话」坐标条当前项停在中间，PM 交付总结看不到，看起来像“没滚到底”。实际滚动条确实在渲染内容的底部，但底部是前一天 21:20 的回复，不是最新消息。
- 根因：会话跨午夜（12-19 20:46 创建，12-20 05:20 交付）。前端把 `chat.jsonl` 与 `timeline.md` 合并成一条流时只按 `HH:MM:SS` 排序；次日 00:00–05:20 被排到前一天 21:xx 之前，最晚时刻 21:20 成了底部。PM 总结实际已写入 `chat.jsonl`（`2026-12-20 05:20:36`）并在 DOM 中；坐标条按 `chat.jsonl` 顺序显示，当前态又取自 DOM 底部，二者矛盾。`/activity` 返回的 `at` 也只有 `HH:MM:SS`，丢失日期。
- 修复：`TimelineEvent.at` 改为完整 `YYYY-MM-DD HH:MM:SS`（历史 `timeline.md` 解析与实时 SSE 一致）；前端合并流按完整时间排序，阶段标题沿用上一条完整时刻；Android 轨迹时间改用 `TimeFmt.clock()` 显示。新增 timeline 单测 2 条与 `T-V05`。
- 验证：`cargo test` 208 通过、`npm run build` 通过、Android `compileDebugKotlin` 通过；重启后 `task-27-20261219-204602` 底部为 05:20 总结、坐标条第 9 条高亮、滚动条在底部；点第 8 条 /「回到最新」/ 切同日会话 / 切回均正常；无 console error。证据：`docs/evidence/chat-cross-day-20261220/`。
- 边界：本轮未重建 Android APK；旧包仍按旧 `event.at` 直接显示，连新后端会在轨迹页显示完整日期，重新构建安装后恢复为 `HH:MM`。本次只修展示排序，不改任务数据/状态。

## 9. 遗留与风险

### 9.1 19 项非卡死异常（未复测，原状）

- 均未在最新 APK 上复测；本轮不宣称修复。按归因分：
  - 在线服务/网络依赖（商店、Ovi 音乐、在线共享、信息播报、网络、留言信箱、My Nokia 等）：缺网络/服务停运/账号依赖；无网络时表现为无变化、转圈后返回或提示。
  - 缺硬件/服务（GPS 数据、声控命令、按键通话、USB、照片等）：模拟器无 GPS/麦克风/基带/PC 连接等。
  - 功能未实现/固件内容限制（播客、播放器、设置向导、词典等）：缺组件/词汇库/媒体内容。
  - 界面/输入/待机异常（搜索输入弹窗、地图黑屏、词典红书退到待机、待机“功能表”残影导致放大/错位）：既有 UI 兼容问题；搜索与蓝牙共享输入弹窗，45 仍未解决，搜索未复测。
- 逐项位置/现象/归因/证据见 `report/FINAL.md` §4；未复测/未修复。

### 9.2 未解决/部分卡死（5 项）

| # | 软件 | 当前状态 | 卡点/需要的工作 |
| --- | --- | --- | --- |
| 09 | 电子邮件… | 宿主不再崩溃；`选项→退出` 后全线程等待/空白；`隐藏`回待机 | `!BackupServer`/`!ecomserver`/`CdlServer` 等服务链互锁；需定位退出时服务关闭/FEP/窗口完成链路 |
| 38 | 同步 | 宿主不再崩溃；guest `SyncMLClientAPI.dll+0x1464` KERN-EXEC 3，未进界面 | guest 侧兼容/异常；需定位 SyncML/网络/数据库调用 |
| 45 | 蓝牙 | 输入弹窗取消/确定后蓝牙页无响应；服务链互锁 | 输入 FEP/窗口完成 + BackupServer/ecomserver/CdlServer 互锁；需完整输入/服务链修复 |
| 24 | 调频收音机 | 打开后无响应；RadioServer op=53 parked；退出无效 | 缺 FM 收音机驱动/服务 HLE 与音频路由；需实现/补全 RadioServer 所需 LDD/音频 |
| 28 | 许可证 | 停在「许可证」；RightsServer `USER 130` panic；FileServer opcode 0x10 AccessDenied | 缺 DRM keystorage/安全文件/`secenv` 语义；需完整 DRM 支撑 |

- 这些均会卡死到需要 force-stop；不属于“小问题”。按用户时间盒已停止继续逆向，如实列遗留。
- 另有 38 的 guest 崩溃、09/45 的死锁与现有 19 项输入/待机异常可能相关；后续修复应从服务链/输入/窗口而不是单点补桩入手。

### 9.3 时间验收的边界

- 已证明：最终 APK 3+1+2 次冷启动无日期/时间向导；guest 本地时间与手机一致、逐分钟走时；日期 `12/20/2026 Sun` 正确；数据/固件完整。
- 未证明：手动在设置里改日期/时间/时区、非 Asia/Shanghai、小时级/跨天走时、其他固件/设备、时间设置后再次重启保持（本轮未手动设置；冷启动直接使用宿主时间）。
- 风险：`init.cpp` 取宿主偏移在跨时区/夏令时环境可能变化；`set_utc_time_and_offset` 忽略 guest offset 写回是“以宿主为权威”的取舍，若用户手动改时区可能不生效；应在后续用例补测。

### 9.4 交付/工程风险

- **未提交**：42 files（+3343/-429）+ 4 未跟踪；包含前序 31 项工作、诊断/实验代码、字体/FBS/窗口等；最终 APK 未与 commit 对应；后续维护难复现。建议整理提交（至少把本轮修复与诊断分离），但本轮未获提交授权。
- **最终 APK 证据边界**：43/46/47 仅在修复集 APK 通过；19 项未复测；24/28/09/38/45 失败证据主要来自修复集 APK（lead 复验 24/28）。完整回归需重跑。
- **诊断代码**：`TASK27_DIAG_ENABLED=false`，但 epoc.cpp 等仍有大量历史诊断/条件分支（+3343 行）；可能影响性能/可读性/未来合并。
- **交付摘要打回数**：`DELIVERY.md` 写“打回 0 次”是重排后计数；全过程实际 3 次不通过+1 次反思；见 §8.11。
- **框架**：AC/TC 同步缺口（§8.8）、注入式用户消息（§8.9）、追问绕过用户确认（§8.1）、时间盒靠用户（§8.7）；均未在 simple-ai-team 修改；本报告仅观察与建议。交付后发现并已修复的跨午夜合并流排序问题见 §8.12。

## 10. 证据索引

| 内容 | 位置 |
| --- | --- |
| 用户侧操作/观察记录 | `docs/evidence/eka2l1-20261219/lead-notes.md`、`00-model-config.png`、`01-docs-ready.png`、`02-user-message-sent.png`、`03-plan-dev-running-2247.png`、`obs-*.png` |
| 用户侧最终复验 | `docs/evidence/eka2l1-20261219/lead-final/`（`c1-t1/t2.png`、`c2-t2.png`、`07-*`、`29-*`、`53-*`、`49-*`、`31-*`、`24-*`、`28-*`、`restored-menu.png`、`data-integrity.txt`） |
| 全量遍历清单与证据 | 会话 `docs/TRAVERSAL.md`、`report/traversal/`（228 张截图、13 份日志片段、完整 logcat/宿主日志、5 张缩略总览） |
| 基线/备份 | 会话 `docs/BASELINE.md`、`baseline/`（base.apk、tar、快照、哈希） |
| 第 1 步报告/检查 | `report/REPORT-1.md`、`report/REVIEW-1.md` |
| 第 2 步根因/修复/复测 | `docs/ROOTCAUSE.md`、`report/REPORT-2.md`、`report/REVIEW-2/3/4.md`、`report/verify/`（13 项复测截图/日志、`apk_sha256.txt`、`data_integrity.txt`）、`report/build_fixes.log` |
| 时间修复/复验 | `report/REPORT-3.md`、`report/REVIEW-3.md`、`report/time_verify/`（`verify_r1~r3_*.png`、host txt、`spot07/29/53*`、`data_integrity.txt`）、`report/build_time.log`、`build_time2.log`、`report/shots/cold_start_check.png` |
| 最终报告/检查/测试/交付 | `report/FINAL.md`、`report/REPORT-5/6.md`、`report/REVIEW-5/6.md`、`report/TEST-1.md`、`report/DELIVERY.md`、`docs/ACCEPTANCE.md`、`docs/TESTS.md`、`docs/HANDOFF.md` |
| 框架反思/用户口吻注入 | `chat.jsonl` 04:42:02 `role=user, injected=true`；`REVIEW-4.md` 决策依据；`lead-notes.md` §7 |
| 统一测试用例 | `docs/testcases/EKA2L1-N86-全流程验收-测试用例.md`（新增专项）；`docs/testcases/测试用例清单.md`（AA 组 + 专项索引） |
| 交付后 UI 排序修复（跨午夜） | `docs/evidence/chat-cross-day-20261220/`（`lead-notes.md`、`before-user-screenshot.png`、`before-repro-1204.png`、`after-fix-1204.png`、`after-fix-1920.png`、`before/after-activity-sample.json`） |

## 11. 附：模型、会话与关键命令

- 模型：三角色 `shangtang/deepseek-flash`（`state.json` 核对）；PM/DEV/TEST 均为 `pi` + 本地 `d:/project/pi-acp/dist/index.js`。
- 会话：`task-27-20261219-204602`；PM 检查 `REVIEW-1~6.md`；开发 `REPORT-2/3/5/6.md`（REPORT-4 为最终报告轮）；独立测试 `TEST-1.md`；交付 `DELIVERY.md`、`FINAL.md`。
- 执行清单最终 3 步（原 5 步）：①基线+遍历（done，`REVIEW-1`）②按用户确认口径完成卡死收口与最终报告（done，`REVIEW-5`；AC-5/AC-10）③最终 APK 真机抽查回归与时间/数据保护核对（done，`REVIEW-6`；AC-6/AC-8/AC-9）。
- 独立测试：TEST 角色只写 `report/TEST-1.md`；按调整后 TC-7（8 通过/5 遗留）与严格 TC-8；`CHECK: PASS`。
- 遍历关键命令：`adb -s 9efe83aa shell input tap <x> <y>`（D-pad/中键/软键）、`adb shell screencap -p` + `adb pull`、`adb logcat -d -v time`、`adb shell cat /sdcard/EKA2L1/EKA2L1.log`、卡死恢复 `am force-stop com.github.eka2l1` + `monkey -p com.github.eka2l1 -c android.intent.category.LAUNCHER 1`。
- 构建/签名：`cmd //c "gradlew.bat assembleRelease"`；`apksigner sign --ks ~/.android/debug.keystore --ks-pass pass:android --key-pass pass:android --ks-key-alias androiddebugkey`；`adb install -r`。
- 最终 APK：`src/emu/android/app/build/outputs/apk/release/app-release-signed.apk`（SHA-256 `4251581322...52c423e6`）；最终设备状态：功能表（05:35）；未清数据/未卸载。
