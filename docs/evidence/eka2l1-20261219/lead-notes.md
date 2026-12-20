# EKA2L1 N86 真实用户测试 — 主测过程记录（滚动更新）

- 目标项目：`D:/project/EKA2L1`（EKA2L1 Symbian 模拟器，内置 Nokia N86 / RM-486 固件）
- 真机：OnePlus A3003（Android 9，LineageOS，序列号 `9efe83aa`），adb 在线
- 测试入口：simple-ai-team Web `http://127.0.0.1:8787`，全程 Chrome MCP 点击/输入/截图（未用 API 驱动）
- 新会话：`task-27-20261219-204602`（工作区 EKA2L1，20:46:02 创建）
- 模型：PM / 开发 / 测试 全部 `shangtang/deepseek-flash`（`state.json` 的 pmModel/devModel/testModel 均为该值）
- 用户角色：不懂技术，只描述现象、给验收标准；不直接改 EKA2L1 源码

## 1. 测试前环境（20:46–20:58，host 时间 Asia/Shanghai）

- simple-ai-team 运行中：`ai-team.exe` pid 9192（10:06:28 构建，含上一轮 F18–F20），8787。
- EKA2L1 工作区已在 UI 中登记；`.ai-team` 为空，新建会话成功。
- 真机状态（20:57–20:58 取证）：
  - EKA2L1 运行中 pid 20634，前台为 `EmulatorActivity`，N86 画面停在「功能表」。
  - 设备时钟正确（`adb shell date` = Sat Dec 19 21:02:26 CST 2026，时区 Asia/Shanghai）。
  - **N86 状态栏时间 17:21（guest 时间比真机慢约 3h41m）**；之后观察到 guest 时间正常走秒/走分（17:21→17:35）。
  - EKA2L1 包：`com.github.eka2l1`，versionName 0.1.0，versionCode 12，lastUpdateTime 2026-12-17 19:39:23；log 版本 `v0.0.0001 (master-4811fbe9e)`。
  - 设备 `/sdcard/EKA2L1/` 配置：`boot-startup-sequence: true`、`boot-startup-entry: phone`、`hide-system-apps: true`；`data/devices.yml` = RM-486 / N00，platver epoc93fp2，ROM `data/roms/rm-486/SYM.ROM`。
  - `/sdcard/EKA2L1/data/drives/c/Private/100058F4/` 为空目录（mtime 12-03 12:36）；101F4CD2/appshell.ini 为 20:35 生成。
- 原 APK：`src/emu/android/app/build/outputs/apk/release/app-release-unsigned.apk`（2026-12-17 19:24:52，107,458,838 B）；源码最后修改 2026-12-17 19:49（晚于 APK 构建 ~25 分钟）。
- 项目 git：HEAD `4811fbe9e`，31 项未提交改动（前置工作），`build-qt/bin/eka2l1_qt.exe` 为 12-11 旧构建（本次真机目标为 Android）。
- 基线截图/日志：`baseline-device-screen-2058.png`、`baseline-device-EKA2L1-2057.log`（7644 行）。

## 2. 用户提交与文档阶段（21:00–21:07）

- 21:00 用户消息（非技术口吻）提出：
  1) N86 功能表逐个软件进入再退出，很多软件卡死；**先全量遍历、逐个记录卡死软件，全部记录完再修复**；
  2) 每次启动/重启弹出「时间」设置界面（默认 09:00，背景功能表）。
- PM 21:00 自动调用 `/plan`；21:01–21:03 文档产出；21:03:21 停下等用户审核。
  - 产出 `docs/REQUIREMENT.md`、`ACCEPTANCE.md`、`HANDOFF.md`、`TESTS.md`；AC-1..AC-10（10 条），TC-1..TC-10。
  - 文档阶段发现：PM 提到“用户时间截图未随消息附带”，并参考项目根 `pm_menu.png` 等；实际用户消息确认了截图内容，实施以真机为准。
- 21:06 用户审核回复：确认文档、补充两张截图内容、**要求先遍历再修复**、第 1 步仅遍历、完成后发清单确认、说明卡死判定标准（无网络/打不开但可返回不算卡死），并提示当前 N86 时间 17:21 vs 手机 21:02 要顺带验证正常走时。
- 21:07:49 PM 提交 5 步执行清单：
  1. 基线记录/备份 + N86 功能表全量遍历与卡死证据汇总（不改修复代码）— AC-1/2/3/4
  2. 汇总卡死清单 + 根因分析 + 功能表卡死修复 — AC-5/7
  3. 修复开机时间不保持并验证正常走时 — AC-8
  4. 重新构建 APK 覆盖安装真机，原卡死软件逐个复测 + 至少 3 次重启验证时间保持/走时 + 数据完整性 — AC-6/7/8/9
  5. 最终交付报告 — AC-10
  顺序符合“先遍历记录、再修复”的用户要求。

## 3. 第 1 步开发遍历（21:07–）

### 3.1 首轮开发（dev，21:07:49–21:19:59）

- 21:09–21:11 完成基线备份（`task-27-.../baseline/`）：
  - `base.apk` 107,531,709 B、`eka2l1_backup.tar` 193,341,440 B、`eka2l1_root_snapshot/` 9642 文件 176.6 MB
  - `adb_devices.txt`、`package_dump.txt`、`device_getprop.txt`、`eka2l1_data_listing.txt`、`logcat_before.txt`、`EKA2L1_before.log`、`git_status_before.txt`、`git_diff_before.sha256`
  - 尚未修改源码（后续需对比 `git_diff_before.sha256`）。
- 21:12 打开「词典」成功（出现“仅安装了英语 下载更多语言”是/否对话框；截图 `evidence/screens/02_open_dictionary.png`），画面正常、有响应。
- 21:12:26 开发用 `adb shell input keyevent 4`（Android 返回键）想退出软件 → **退出的是手机壳**，回到 KeydroidX 桌面/应用列表；非软件卡死。21:13–21:17 开发排查后确认：Android 返回键会触发 `exitPhoneSystem`，不能用来判断软件退出。
- 21:15 起开发排查「如何重新进入手机」；21:17:48 点应用列表右上角手机图标成功进入 N86。
- 21:18:52 `09_boot_state.png`：**重启后弹出「日期」设置界面，默认 `02/01/2010`**（在「时间」之前，用户截图只覆盖了时间一步）。
- 21:19:49 点「确认」→ `10_after_date_confirm.png`：**弹出「时间」设置界面，默认 `09:00`**（与用户截图一致，背景为功能表；另有半透明「功能表」残影）。
- 21:19:59 **用户补充消息触发了 PM 强制替换正在执行的任务**：事件“PM 派发了新任务书，替换了执行中的旧任务 / PM 通过控制接口停止了开发”，21:20:00 重新“开发开始实现”；开发会话轮换（devSessionSeq=1，devSessionId 置空）。首轮遍历被迫中断重来（首轮仅完成了基线、词典一次进入、日期/时间向导截图）。

### 3.2 第二轮开发（dev 新会话，21:20–）

- 新任务书补充了用户提供的进入/退出方式和遍历范围；仍禁止修复代码。
- 21:21:57 点「确认」通过时间向导 → `after_confirm.png`；**N86 状态栏时间只显示 `01:03`（设置的是 09:00，偏差 -8h）**。
- 21:22 功能表首屏 12 项；上滑未滚动（`menu_page2.png` 仍是首屏）；改用 D-pad 下键滚动成功：
  - 滚动页（`menu_scrolled.png`）：互联网收…、搜索、电子邮件…、地图、Adobe Reader、照片、**Quickoffice、Zip 管理器、设置向导、播客、视频中心、播放器**（后面 6 项为首屏未显示）。
  - 再往下（`menu_end.png`）：**USB、信息播报、三维铃声、语音、Ovi 音乐、调频收音机、手机转移、按键通话、词典、许可证、标记、GPS 数据**（下方仍有滚动条）。
  - **功能表实际软件远多于应用列表的 14 个**；用户此前“14 个”的口头提示只对应应用列表，需以功能表翻到底的实际条目为准。
  - **最终核对：功能表共 19 行 / 55 项**（18 行 × 3 + 第 19 行仅「帮助」1 项，居中列）。开发 21:34–21:35 通过逐行滚动截图还原（`top_try.png`、`rows18_19.png`、`row19.png` 等）：
    1) 软件更新/商店/词典；2) 手机设置/My Nokia/在线共享；3) 互联网收…/搜索/电子邮件…；4) 地图/Adobe Reader/照片；
    5) Quickoffice/Zip 管理器/设置向导；6) 播客/视频中心/播放器；7) USB/信息播报/三维铃声；8) 语音/Ovi 音乐/调频收音机；
    9) 手机转移/按键通话/词典；10) 许可证/标记/GPS 数据；11) 多媒体资料/Demo/声控命令；12) 程序管理/文件管理/连接管理；
    13) 设备管理/同步/通讯记录；14) 名片夹/单位换算/网络；15) RealPlayer/关于本产品/蓝牙；16) 单键拨号/记事本/时钟；
    17) 计算器/日历/情景模式；18) 留言信箱/设置/录音器；19) 帮助。
  - 注意：第 1 行与第 9 行均出现「词典」，图标不同（ABC / 中），按两个条目分别记录；**应用列表 14 项只是可启动子集，功能表实际 55 项**。用户此前口头“14 个”不完整，最终以 55 项全量遍历为准。
  - 开发 21:35 起在菜单顶部，准备对 55 项逐项「进入 → 观察 → 退出」并截图/日志取证。
- **时间异常**：通过向导确认 09:00 后，状态栏先显示 01:03（21:22），随后 21:23 的 `menu_scrolled.png` 又显示 17:01，21:24 `menu_end.png` 显示 17:02；时间明显不正确/发生跳变（待团队根因确认）。

### 3.3 观察到的过程问题（待最终定性）

1. 用户一条补充说明导致 PM 停掉运行中的开发并重派任务（21:19:59），遍历从 21:20 重来；基线保留，但浪费约 10 分钟，并且中断时设备正停在时间向导，状态衔接靠开发自愈。
2. 用户“应用列表 14 个”提示不完整：功能表实际有更多内置应用；PM 文档/任务书写了“14 个”，需团队以功能表实际翻页为准并修正文档，否则可能漏测。— **待用户/团队修正**
3. 首轮开发误用 Android 返回键导致手机壳退出，开发已自行发现并改正；PM 也在更新后的任务书中明确禁止。
4. UI 残影：功能表/时间/词典画面上均有半透明“功能表”残影（用户截图亦有）；待判断是否属本次范围（记录为界面观察项）。
5. N86 guest 时间与真机时间偏差大且确认后跳变；用户已要求 AC-8 同时验证“正常走时/偏差合理”。
6. 开发尝试“直接点图标”开启软件失败（N86 非触摸界面，需 D-pad 选中 + 中间 OK 键或「打开」软键）；脚本误操作点了「退出」软键，功能表退出到待机主屏；待机主屏本身正常（`01_softupdate_out.png`/`27_dict_red_out.png`）。**点击待机屏幕中间半透明「功能表」残影位置（约 400,1180）后，界面出现明显放大/错位/白块**（`back_to_menu_test2.png`、`standby_ghost_menu_test.png`）：状态栏与日期被裁切、内容放大偏移、底部白色空白区、软键只剩半截；**2 次复现**（21:38、22:50）；开发 force-stop 重启 App 后恢复。此项作为额外 UI 缺陷记录，待确认是否与本次范围/根因相关。用户截图中的「功能表」残影在多个界面均可见。
7. 第二次冷启动 App（21:39–21:43）再次出现「日期 02/01/2010」→「时间 09:00」向导，证实每次启动都弹且日期+时间两步；仅手动按软键确认后才能进功能表。
8. 21:45 开发改用 D-pad 选中 + 中间 OK 键：成功打开「软件更新」（显示免责声明，接受/拒绝），说明启动应用的真实操作方式可用；遍历从 21:45 起继续。

### 3.4 逐项遍历初步结果（22:00–22:13，开发取证；尚在继续）

证据目录：`task-27-.../report/traversal/screens/`、`report/traversal/logs/`。已观察到的典型项：
- **01 软件更新**：可打开，显示「免责声明」+「接受/拒绝」，右侧软键可退出回功能表；非卡死。
- **02 商店**：选中后按 OK/等待 8s+、重试多次均停留在功能表，未进入；功能表仍可移动选择 → 记为“打不开/启动无响应”类异常（非整机卡死）。
- **03 词典（ABC）**：可打开；弹出「仅安装了英语 下载更多语言」是/否提示；右侧软键可退回功能表；非卡死。
- **04 手机设置**：实际进入 4 步「设置向导」（步骤1/4 更改显示语言…），右侧软键为「跳过」；逐步跳过后到「就绪」，左软键「确认」完成并回功能表；耗时但非卡死。完成中图标出现角标。
- **05 My Nokia**：按 OK 等待 6s 仍停留功能表，未打开；功能表可操作 → 打不开/启动无响应类异常。
- **06 在线共享**：按 OK 后图标右上出现绿色转圈，功能表保持可见，等待 ~20s 未进入；此时按 D-pad 下键**仍能移动选择**（截图 `06_share_after_down.png`），说明功能表未完全卡死；判为“启动挂起/进不去”，非整机卡死。转圈持续存在。
- **07 互联网收…（实际标题「互联网收音机」）**：打开后进入「重要说明」页（继续/退出，见 `07_internet_radio_in.png`）；**按右侧软键「退出」时** 22:06:53 **EKA2L1 Android 进程 SIGSEGV 崩溃**（`Fatal signal 11 (SIGSEGV), code 1 (SEGV_MAPERR), fault addr 0x0`，tid 28952/Thread-4），Android 杀掉进程并回到桌面（KeydroidX）；logcat 栈：`kernel_obj::destroy()+24` ← `object_ix::close` ← `kernel_system::close` ← `lib_manager::call_svc`；EKA2L1.log 末尾有 `session::send(): ... session_msg_link ALREADY QUEUED (double-enqueue of a single sync_msg slot)`（其中 sender=InternetRadio 等多条）。证据：`screens/07_internet_radio_in.png`、`07_internet_radio_out.png`、`logs/logcat_crash_07_internet_radio.txt`、`logs/eka2l1_crash_07_internet_radio.log`。**这是“退出时崩溃”的硬证据（宿主崩溃，非 guest 画面冻结）。**
  - 开发 22:08–22:12 force-stop/重启 App → 点手机图标 → 日期/时间向导 → 功能表，恢复继续（`recover_07_menu.png`）。
- **08 搜索**：打开后出现 Android 原生「输入文本」对话框（取消/确定，背景是 Symbian 搜索界面），属于 EKA2L1 Android 文本输入交互；右侧软键/取消操作后回到功能表，搜索图标上留下转圈；非卡死。证据 `08_search_in.png`、`08_search_out2.png`。
- **09 电子邮件…**：22:15:21 启动，约 22:15:28 **EKA2L1 崩溃（SIGABRT）**：`Abort message: terminating due to uncaught exception of type std::length_error: vector`；logcat 栈 `#00 abort+112` → `#01 libnative-lib.so`；Android 杀进程回桌面；随后截图 `09_email_out.png` 为桌面。与 07 不同崩溃类型（07=SIGSEGV null deref，09=SIGABRT length_error）。证据 `screens/09_email_in.png`、`09_email_out.png`、`logs/logcat_crash_09_email.txt`、`logs/eka2l1_crash_09_email.log`。开发 force-stop 重启 + 手机图标 + 日期/时间向导 → 恢复（`recover_09_phone*.png`，约 22:19:37 弹出时间向导）。
- **10 地图**：打开后为黑屏（`10_maps_in.png`，仅软键与「功能表」残影），右侧软键退出回功能表；图标留转圈；非卡死（黑屏/加载）。
- **11 Adobe Reader**：正常打开显示 Adobe Reader LE 1.5 启动画面；右侧软键「退出」回功能表；非卡死。
- **12 照片**：按 OK 无界面变化/未打开（重试一次仍无响应）；功能表可操作；启动无响应类异常。
- **13 Quickoffice / 14 Zip 管理器**：可打开、可退出回功能表；退出后图标仍显示转圈（后台/忙状态残留）。
- **15 设置向导**：按 OK 后图标转圈约 12s，未进入界面，随后转圈消失、回功能表；可操作、无需重启；启动未成功类异常。
- **16 播客**：无响应/未打开（无转圈）；功能表可操作。
- **17 视频中心**：可打开、可退出；非卡死。
- **18 播放器**：无响应/未打开；功能表可操作。
- **19 USB / 20 信息播报**：无可见界面/未打开；功能表可操作（USB 也可能为无界面切换，记录为无可见变化）。
- **21 三维铃声 / 22 语音**：可打开、可退出回功能表。
- **23 Ovi 音乐**：按 OK 无打开/无界面变化（待开发确认）；功能表可操作。
- **24 调频收音机**：正常打开（显示收音机/频率界面，软键「选项/退出」）；按「退出」软键**无反应**，屏幕不变；按 D-pad 上键、再次按退出均无变化（`24_fm_radio_keytest.png`、`24_fm_radio_exit_retry.png`，与 `24_fm_radio_in.png` 同大小/画面）；等待 6s 后仍不变，时钟停在 17:15；按左软键「选项」也无变化（`24_fm_radio_frozen_after_wait.png`、`24_fm_radio_leftkey.png`）；EKA2L1 宿主进程仍存活。**符合“画面/按键无响应、只能重启”的卡死定义**。开发 22:41 用 force-stop 重启 App 恢复（`recover_24_phone*.png`、`recover_24_menu.png`）。
- **25 手机转移**：可打开（有提示界面）、可退出回功能表；退出后图标留转圈。
- **26 按键通话**：无响应/未打开；功能表可操作。
- **27 词典（红底“中”图标，row9 col3）**：打开后显示「词典的内容不存在 安装词汇数据库」提示（背景为功能表行 7-9），软键无标签；按右侧软键后回到**待机主屏**（`27_dict_red_out.png`，非崩溃/非卡死），需要再进功能表继续；属于导航状态变化，不应记为崩溃。
- **28 许可证**：按 OK 后功能表标题变为「许可证」、图标网格仍在，但界面**冻结**：等待 10s+ 无变化，D-pad/按键无响应（`28_license_wait10.png`、`28_license_keytest.png` 与 `28_license_in.png` 字节相同）；EKA2L1 宿主进程存活。EKA2L1 日志显示 `RightsServer` 反复 spawn/被强杀（开发记录）。**判定为卡死（第 2 个典型卡死：24 调频收音机、28 许可证）**；只能 force-stop 重启。开发 23:00 用 helper 重启恢复（`rec28_recover.png`）。
- **29 标记**：按下 OK 后 EKA2L1 立即崩溃回 Android 桌面（`29_mark_in.png` 已是 KeydroidX 桌面，`29_mark_out.png` 同）。23:01:01 `Fatal signal 6 (SIGABRT)`，线程 `RxCachedThreadS`，`Abort message: terminating due to uncaught exception of type std::length_error: vector`；EKA2L1.log 末尾有 `Landmarks.exe` / `EPosLmServer` spawn 与 double-enqueue 警告。证据：`logs/logcat_crash_29_mark.txt`、`logs/eka2l1_crash_29_mark.log`。**与 09 同类（length_error vector）、与 07 不同（SIGSEGV）**；这是第 3 个崩溃项。
- **30 GPS 数据**：可打开、可退出回功能表；非卡死。
- **31 多媒体资料**：可打开（`31_multimedia_in.png`），按右侧软键退出时 **EKA2L1 崩溃回 Android 桌面**；23:05:41 `SIGABRT`，线程 Thread-4，`std::length_error: vector`；证据 `logs/logcat_crash_31_multimedia.txt`、`logs/eka2l1_crash_31_multimedia.log`。**与 09/29 同类（length_error vector）**；第 4 个崩溃项。开发 23:10 重启恢复（`rec31_recover.png`）。
- **32 Demo**：可打开、可退出；非卡死。**33 声控命令**：无响应/未打开。
- **34 程序管理 / 35 文件管理 / 36 连接管理 / 37 设备管理**：均可打开并退出回功能表（分别见 `34_app_mgr_*`、`35_file_mgr_*`、`36_conn_mgr_*`、`37_dev_mgr_*`）；非卡死。
- **38 同步**：按下 OK 后崩溃回 Android 桌面（`38_sync_in.png` 已是桌面）；23:14:14 `SIGABRT`，线程 `RxCachedThreadS`，`std::length_error: vector`；证据 `logs/logcat_crash_38_sync.txt`、`logs/eka2l1_crash_38_sync.log`。**第 5 个崩溃项，与 09/29/31 同类**。开发 23:15 恢复后继续。
- **39 通讯记录 / 40 名片夹 / 41 单位换算**：均可打开并退出回功能表；非卡死。**42 网络**：无响应/未打开；功能表可操作。
- **43 RealPlayer**：按下 OK 后崩溃回 Android 桌面（`43_realplayer_in.png` 已是桌面）；23:22:54 `SIGABRT`，线程 `RxCachedThreadS`，`std::length_error: vector`；证据 `logs/logcat_crash_43_realplayer.txt`、`logs/eka2l1_crash_43_realplayer.log`。**第 6 个崩溃项，与 09/29/31/38 同类**。开发 23:23 后恢复继续。
- **已确认的 length_error 崩溃应用（至 46）**：09 电子邮件…、29 标记、31 多媒体资料（退出时）、38 同步、43 RealPlayer、46 单键拨号；另 07 互联网收…为 SIGSEGV（kernel_obj::destroy）。共 7 个崩溃项 + 2 个典型卡死（24 调频收音机、28 许可证）。
- **45 蓝牙**：打开后弹出 Android「输入文本」/Symbian「我的手机名称」编辑框；关闭/操作后蓝牙设置界面软键空白，左右软键、D-pad 均无响应，但时钟仍在走（系统存活）；无法退出，开发 23:37 force-stop 重启（`45_bluetooth_*`、`rec45_recover.png`）；判为输入模态/无响应类卡死（待报告确认归类）。
- **46 单键拨号**：按下 OK 后立即崩溃回 Android 桌面（`46_speed_dial_in.png` 为桌面）；23:39:06 `SIGABRT`，线程 `RxCachedThreadS`，`std::length_error: vector`；证据 `logs/logcat_crash_46_speed_dial.txt`、`logs/eka2l1_crash_46_speed_dial.log`。**第 7 个崩溃项，与 09/29/31/38/43 同类**。开发 23:40 重启恢复，继续 47-55。
- **47 记事本**：按下 OK 后崩溃回桌面；23:44:01 `SIGABRT`，`RxCachedThreadS`，`std::length_error: vector`；证据 `logs/logcat_crash_47_notes.txt`、`logs/eka2l1_crash_47_notes.log`。**第 8 个崩溃项，同类**。
- **48 时钟**：加载较慢，但可打开并退出回功能表；非卡死。
- **49 计算器**：按下 OK 后崩溃回桌面；23:47:05 `SIGABRT`，`RxCachedThreadS`，`std::length_error: vector`；证据 `logs/logcat_crash_49_calculator.txt`、`logs/eka2l1_crash_49_calculator.log`。**第 9 个崩溃项，同类**。开发 23:49 重启恢复，继续 50-55。
- **50 日历 / 51 情景模式**：可打开、可退出（`50_calendar_*`、`51_profiles_*`）；非卡死。**52 留言信箱**：无响应/未打开（`52_voicemail_in.png` 与 pre 字节相同）；功能表可操作。
- **53 设置**：按下 OK 后立即崩溃回 Android 桌面（`53_settings_in.png` 已是桌面）；23:54:02 `SIGABRT`，`RxCachedThreadS`，`std::length_error: vector`；证据 `logs/logcat_crash_53_settings.txt`、`logs/eka2l1_crash_53_settings.log`。**第 10 个崩溃项，同类**。开发 23:56 重启恢复。
- **54 录音器**：可打开、可退出回功能表；非卡死。
- **55 帮助**：打开较慢，先显示搜索栏与「选项/打开/退出」；第一次右侧软键点在界面就绪前未退出，界面就绪后再退出（开发 00:00 处理）；非卡死（加载稍慢）。
- **最终遍历完成**：55/55 全部进入并尝试退出（含转圈/无响应/崩溃/卡死的恢复后继续）；开始汇总 `docs/TRAVERSAL.md` 与 `report/REPORT-1.md`。

## 4. 第 1 步收口、检查与用户确认（00:15–00:37）

- 00:15–00:22 开发产出 `docs/BASELINE.md`、`docs/TRAVERSAL.md`（19 行 55 项完整清单 + 汇总 + 证据索引 + 4 条待确认）、`report/REPORT-1.md`、`report/TRAVERSAL.md`、`report/BASELINE.md`；13 份 `snippet_*.txt`、5 张 `report/traversal/sheets/in_sheet_1..5.png`、228 张遍历截图就绪。
- **第 1 步最终统计**：正常 23、非卡死异常 19、卡死 13（10 个崩溃 + 3 个界面/输入无响应）。
  - 卡死（崩溃）：07 互联网收音机（退出 SIGSEGV）、09 电子邮件…（SIGABRT length_error）、29 标记、31 多媒体资料（退出）、38 同步、43 RealPlayer、46 单键拨号、47 记事本、49 计算器、53 设置（均 SIGABRT length_error）。
  - 卡死（界面/输入无响应）：24 调频收音机（RadioServer op=53 parked）、28 许可证（RightsServer 循环）、45 蓝牙（Android 输入弹窗后软键空白/按键无响应）。
  - 非卡死异常 19 项：商店、词典（灰）、My Nokia、在线共享、搜索、地图、照片、设置向导、播客、播放器、USB、信息播报、Ovi 音乐、按键通话、词典（红）、GPS 数据、声控命令、网络、留言信箱。
- **AC-3 核对**：`git diff | sha256sum` 与 baseline `5ed1992b...` 一致；`git status --short` 仍 31 项（仅原基线未提交改动 + 2 个原未跟踪文件）；未改源码/固件/构建脚本；临时脚本已清理；`report/TRAVERSAL.md`、`report/BASELINE.md` 已落盘。开发未执行 uninstall/pm clear/清数据。
- 00:24:40 PM 开始检查；00:27:05 产出 `report/REVIEW-1.md`（通过）；00:27:46 第 1 步完成（1/5）。
- 00:27:59 PM 向用户汇报 55 项清单/13 卡死/19 非卡死异常/23 正常，并明确“按你之前的要求，先把清单和证据交给你确认，确认后我再派第 2 步”。
- **流程问题（框架）：00:27:59 框架在 PM 未派活时“再催一次（第 1/2 次）”；PM 于 00:29:03/00:29:20 直接派发第 2 步**，此时用户尚未回复确认。→ 用户“第 1 步完成后发我确认后再修”的确认节点被框架追问绕过。虽然遍历已全部完成、“先遍历后修复”未破坏，但 PM 的“等确认”承诺没有机制保障；建议框架在 PM 明确等待用户确认时暂停清单追问/识别用户审批门。该点记入报告“流程问题”。
- 00:30:13 开发上下文触发压缩（Compaction completed；压缩前 287,979 tokens，阈值 150,000）；开发基于任务目录/文档继续第 2 步。
- 00:33:06 用户补充确认：以 55 项为准（14 是应用列表子集，用户数漏）、13 项卡死分类同意；要求 19 项非卡死异常逐项归因/报告状态、时间验收含“显示正确+走时正确+偏差合理”、不要打断第 2 步；后续扩大/缩小范围/改数据/交付前先等用户确认。00:34:17 PM 回复已更新 REQUIREMENT/ACCEPTANCE/TESTS/HANDOFF，未打断第 2 步。
- **第 2 步已开始**（00:29:03 派发；dev 新轮，任务：13 项卡死根因分析 + 修复 + 构建/覆盖安装 + 13 项真机复测；时间问题留第 3 步；19 项非卡死异常不扩大修改，但需归因并在最终报告列状态）。
- 开发方向（00:35 观察）：`std::length_error` 崩溃线程为 `RxCachedThreadS`/`Thread-4`，开发正在排查 `getApps`/`launchApp`/`ucs2_to_utf8`/`native-lib.cpp` 等路径，尚未定论。

## 5. 第 2 步根因分析与调试（00:29–）

- **关键发现（00:42–00:46）**：设备上安装的 baseline APK 是 **2026-12-17 19:24 构建**（lastUpdate 19:39），**不含当前工作区全部未提交源码改动**；当前源码含前序 task-27 的大量改动（源码注释含 `task-27 step 2/4/5`、`AC-1/AC-5`、`TASK27_DIAG_ENABLED=false` 等，说明此前已有同任务的诊断/修复尝试；`.ai-team` 旧目录已清理）。→ 本步先按当前源码 `assembleRelease`（1m26s）+ debug keystore 签名 + `adb install -r`（保留数据；签名证书与基线一致：Android Debug / `b4a18948...`），00:46:24 安装成功（versionCode=12/versionName=0.1.0）。
- 00:47–00:50 用当前源码 APK 复测：先误开照片（无响应），再打开电子邮件…，**仍然崩溃**（`current_email2.png` 为 Android 桌面，进程死亡）。说明当前源码也未修复该 `std::length_error` 崩溃；前序改动只是部分工作。
- 00:56 起开发用调试构建/日志定位（`build_debuglen.log`，01:02:37 安装，新增临时诊断修改 `svc.cpp`/`libmanager.cpp`/`loader/loader.cpp`，后续需核对是否保留/清理）；并抓 `maps_07.txt` 等。
- 01:05–01:09 观察：
  - 开发对 `std::length_error` 的候选根因：`parse_e32img_header` / `parse_e32img` 在验证前 `resize`、未校验读取长度/未零初始化；`is_e32img` 短读；`validate_e32img_layout` 上次只补了一部分。开发准备修 `e32img.cpp` 的 header/read 校验。
  - 07 互联网收音机在新的当前源码 APK 中复现崩溃，栈变为 `property::cancel`（`property_reference`/`threadsafe_cn_queue`/deque 迭代，疑似属性/订阅生命周期/并发释放，fault 地址随机），与旧 APK 的 `kernel_obj::destroy` 栈不同；开发正在查 `property.cpp`/`queue.h`/`svc.cpp` 及既有 `msg-life`/`msg_life` 诊断代码。说明前序源码改动改变了崩溃表现但未消除。
- 结论待定；开发尚未产出 `docs/ROOTCAUSE.md` 与正式修复。进程/框架层面目前无崩溃，PM 已更新 55 项范围；开发在 01:10 仍在调试。

## 6. 第 2 步根因收敛与修复实施（01:20–）

> 以下为开发在会话中记录的根因判断（待 `docs/ROOTCAUSE.md` 与最终复测确认；此处为过程记录）。

- **45 蓝牙根因（01:23–01:24）**：打开蓝牙时弹出 Android 原生输入弹窗（`ehui_open_input_view`/`Emulator.showInputDialog`）；用户点弹窗外部/返回使 AlertDialog 被取消时，**未回调 `Emulator.submitInput`/`on_finished_text_input`**，guest 侧文本请求一直悬挂，蓝牙页面软键/按键从此无响应。修复方向：Android 侧对话框外部取消/返回时也完成/关闭 guest 请求（或设为不可外部取消），并清理 inputDialog 状态。
- **28 许可证根因（01:13）**：`RightsServer` 反复重启/被杀；`drmbb5keystorage.dll` 需要 `secenv` 逻辑设备（LDD），EKA2L1 未实现 → `logical_channel_create` 返回 `KErrNotFound` → `User::Leave(-1)` → 循环，许可证界面停在网格。修复方向：补充 `secenv` LDD（或等效安全环境通道）实现并注册到 LDD 工厂。
- **24 调频收音机根因（01:27–01:35）**：手动快照显示 44 个线程全部 wait；VisualRadio 与 RadioServer 互相等待；RadioServer 的 recent SVC 为 `0xa(logical_channel_request)->0`，即某 LDD 的 `do_request` 返回 KErrNone 却**未完成 notify_info**，guest 线程永久等待；`ecomm`/`hal`/`mmcif`/`ekeyb`/`videodriver` 等存在该模式。修复方向：stub LDD 的 `do_request` 完成请求状态（或返回错误并 complete），避免请求悬挂。
- **length_error 崩溃根因（01:05–01:13）**：`parse_e32img_header` / `parse_e32img` 在读取/验证 E32 头前 `resize`，未校验短读/头字段，坏数据可导致 `std::vector` `length_error`；`validate_e32img_layout` 前序只补了一部分。修复方向：安全读取、零初始化、bounds/字段校验后再 resize；`is_e32img` 短读保护。
- **07 互联网收音机崩溃根因（01:09–01:36）**：当前源码 APK 复现为 `property::cancel` 中 `property_reference`/订阅队列相关崩溃，疑似 `delete_prop`/属性销毁后仍返回/取消（dangling property pointer）；旧 APK 的 `kernel_obj::destroy` 与此前的 double-enqueue/对象生命周期同类。修复方向：`delete_prop` 先 `mark_deleted`+减引用再返回、`get_prop` 检查 deleted、`property_reference` 生命周期/owner 引用计数、取消时保护已销毁属性。
- **01:37** 开发开始实施补丁：`e32img.cpp` 头/边界校验；`delete_prop`/`property` 生命周期；新增 `secenv` LDD（CMake/注册/实现）；并计划处理 stub LDD `do_request` 完成、蓝牙输入弹窗取消。随后将重建、覆盖安装、真机逐项复测 13 项并写 `docs/ROOTCAUSE.md`/`report/REPORT-2.md`。
- 注意：开发已临时把 `epoc.cpp` 的 `TASK27_DIAG_ENABLED` 改为 `true` 并加调试输出（`epoc.cpp`、`svc.cpp`、`libmanager.cpp`、`loader.cpp` 等）；最终交付前需确认调试开关/日志已恢复或明确保留策略（`TASK27_DIAG_ENABLED=false` 为默认）。
- **02:05 构建成功（10m32s），02:06:07 覆盖安装新 APK（lastUpdateTime=02:06:07）**；开始真机复测 13 项（`report/verify/`，脚本 `_dev_verify.py`）。
- **02:08–02:13 首轮复测（当前修复 APK）**：
  - **53 设置：通过**。打开了设置界面，右侧软键退回功能表（`verify/53_settings_in.png`/`53_settings_out.png`；logcat 无新 Fatal）。注意 `53_settings_crash_tail.txt` 里是设备累计 crash log 的旧记录（`utc=7EA-12-19 16:49:36Z`=00:49，旧诊断构建），不是 02:09 这次；以 logcat 无 Fatal 为准。**不要误读为 53 仍崩溃。**
  - **07 互联网收音机：通过**。打开「重要说明」，右侧退出回功能表（`verify/07_internet_radio_*.png`；无新 Fatal）。property/delete_prop 生命周期修复生效。
  - **09 电子邮件…：不再崩溃，但退出路径待确认**。打开「电邮服务」并弹出「未定义电子邮件信箱 创建信箱 是/否」；右侧软键标签为「隐藏」，点一次仍在应用内；需通过「选项→退出」等正确路径退出并复测。`verify/09_email_*`。
  - **24 调频收音机：复测 in/out 仍是收音机界面**（右侧退出一次未回功能表）；需看日志判断是仍未处理退出还是 LDD 修复未覆盖。
  - **28 许可证：复测 in/out 仍停在「许可证」标题网格**（未退出/仍挂起）；`secenv` stub 可能不足或请求模式不同，待查。
  - **45 蓝牙：复测 in/out 仍为蓝牙页**（未回功能表）；输入弹窗取消修复可能只完成 guest 请求，页面仍需第二次退出或另有原因，待查。
- 修复补丁已包含：e32img 校验、property/delete_prop 生命周期、stub LDD do_request 完成、`secenv` LDD、Emulator 输入弹窗取消处理。目前确定修好：07、53（09 不再崩溃，退出路径待确认）；24/28/45 仍待解决；29/31/38/43/46/47/49 尚未复测。

## 7. 用户时间盒与第 2 步收口（02:28–）

- **02:28 用户发出时间盒/优先级**：已经跑了很久，要尽快看到可验收结果；先完成 13 项中能复测的（07/53 已通过、09 确认退出、29/31/38/43/46/47/49 补测、45 再确认）；24/28 若需继续逆向/补底层服务，最多再 20 分钟，收不了就如实列未解决；然后**立刻做第 3 步时间问题**（不再弹日期/时间 + 时间正确走时），最后检查/独立测试/交付，报告逐项列已修/未修、19 项非卡死异常、流程问题与遗留，不许虚报。
- 02:32:41 PM 按用户优先级**停止当前开发并替换第 2 步任务书**（保留源码/构建/证据）；02:32:42 新 dev 会话启动；02:32:46 PM 回复：先完成 13 项复测，24/28 最多再 20 分钟，补齐 ROOTCAUSE.md/REPORT-2.md（含 19 项非卡死异常逐项归因与状态），第 2 步收口检查后立即派第 3 步时间修复。
- 观察：用户时间盒触发了 PM 再次“停开发重派”，但这次是合理收口；前序源码/构建/验证证据都保留，新 dev 通过 `.dev-step2*.json`、`docs/`、`report/verify/` 接手。此过程可作为“用户控制优先级/时间盒”的流程观察。

### 7.1 第 2 步收口复测结果（新 dev，02:33–）

- **07 互联网收音机：通过**（无崩溃，退出回功能表）。
- **53 设置：通过**（打开设置、退出回功能表；此前 `53_settings_crash_tail.txt` 的 `utc 16:49Z` 是 00:49 旧诊断构建的累计崩溃，不是 02:09 复测）。
- **09 电子邮件…：部分/失败**。不再崩溃，能打开「电邮服务」并出现「创建信箱 是/否」；右侧软键是「隐藏」；通过「选项→退出」后进入**深蓝空白屏、全线程等待（手机死锁）**，未回功能表（`verify/09_email_retest_*`）。→ 不满足“正确退出回功能表”；列为未解决/部分修复。
- **45 蓝牙：失败（未修复）**。输入弹窗修复未生效：重测 `45_bluetooth_retest1/2/3.png` 仍为蓝牙页+输入框/软键无响应；需继续定位（Android 弹窗/虚拟键盘/Symbian 输入模态）。
- **24 调频收音机：失败**（复测 in/out 仍收音机界面，退出无响应；LDD do_request 完成与 secenv 改动未解决）。
- **28 许可证：失败**（`secenv` stub 后 RightsServer 仍恐慌 `USER 130`，许可证界面仍挂起；完整 secenv/DRM 语义未实现）。
- **29 标记 / 31 多媒体资料 / 38 同步 / 43 RealPlayer / 46 单键拨号 / 47 记事本 / 49 计算器**：02:46 起逐个复测中（`verify/29_mark_*` 等）；待汇总。
- **ROOTCAUSE/REPORT-2/第 3 步时间修复**：待产出（用户时间盒要求尽快收口，24/28 最多再 20 分钟，随后立刻做时间问题）。

### 7.2 第 2 步收口与检查（03:24–03:32）

- `docs/ROOTCAUSE.md`（19KB，03:22–03:27）、`report/REPORT-2.md`（13.7KB，03:27:56）、`report/REVIEW-2.md`（03:30:25）完成。
- 最终 13 项状态（团队/检查确认）：**通过 8 项**：07、29、31、43、46、47、49、53；**部分通过 1 项**：38（宿主不再崩溃，但 guest `SyncMLClientAPI.dll+0x1464` 自身访问违规退出，无法进同步界面）；**失败/未解决 4 项**：09（不再崩溃，但“选项→退出”后全线程等待死锁；隐藏只回待机）、45（输入弹窗取消后服务链死锁）、24（RadioServer op=53 parked，缺 FM 驱动/HLE）、28（RightsServer `USER 130` panic 循环，缺 DRM keystorage/secenv 语义）。
- 19 项非卡死异常逐项归因（多为在线服务停运/缺网络/硬件或功能未实现/固件内容限制）；除共享输入弹窗路径外**均未在最新 APK 上复测**；报告如实写“未改、未复测；原现象”，未算已修。
- 检查结论：**不通过**（AC-7 未达 13/13；AC-5 通过）；“本轮进展：有实际进展”；下一步指令聚焦 **第 3 步开机日期/时间问题**，明确不再继续逆向 09/38/45/24/28，不虚报。
- 03:32:02 框架按“打回修复（第 1 次）”派发时间修复任务（rejectCount=1）；新 dev 03:33 起接手时间问题。**注意：计划第 2 步仍为 doing（AC-7 未通过），时间修复在“打回修复”轮内执行，而非计划第 3 步正式推进；PM 需在后续把清单步骤状态/交付口径对齐。**

### 7.3 第 3 步时间修复（03:33–）

- 真机基线复测（`report/time_before_*`）：每次冷启动仍出现「日期 02/01/2010」→「时间 09:00」；按确认后状态栏先后出现 01:02、17:01 等；开发分析：在 03:38 设 09:00 后，03:39 显示 17:01、03:42 显示 17:04，即**以 09:00 为基准正常走时**（比主机快/慢由设定值决定），并非停走；根因是首次启动向导默认 09:00 覆盖了本应使用的主机时间。
- **根因定位**：
  1) N86 原生电话启动顺序里 `startup.exe`（首次使用日期/时间向导）先于 `menu2` 执行；`phone_boot_shell_is_up()` 的跳过条件在 startup 时尚未满足，导致每次启动都进入 startup.exe → 弹日期/时间向导。修复：在原生电话启动路径跳过 startup.exe（不再首启向导）。
  2) `set_utc_time_and_offset` 对 `time_set_local_time`/`time_set_offset` 处理不完整（UTC/本地时间/时区偏移换算），且 `timezone` 初值/内核 offset 未统一；修复：按 local/offset 语义换算 guest 时间、更新 kernel `utc_offset`，初始化时区偏移取宿主当前偏移。
- 03:44 修改：`src/emu/system/src/epoc.cpp`、`src/emu/services/src/init.cpp`、`src/emu/kernel/include/kernel/kernel.h`、`src/emu/kernel/src/kernel.cpp`、`src/emu/kernel/src/svc.cpp`；03:46 开始 Android release 构建（`report/build_time.log`）。随后计划：覆盖安装、连续至少 3 次重启验证无日期/时间弹窗 + N86 时间正确走时（与手机时间对比）、抽查 07/53/29、数据/固件完整。
- **03:57 首轮时间构建成功（11m28s）/ 03:59 安装**：3 次重启中第 1 次（04:00）无弹窗、状态栏 04:00 正确；但 04:02 状态栏变 20:02（UTC）——**时区偏移丢失**（`set_utc_time_and_offset` 把 guest 写回的 offset=0 当成权威，或 offset 逻辑方向不对）。开发撤回 offset 写回逻辑、改为“宿主 UTC 偏移为权威、忽略 guest 偏移写回”，仅保留 `mode & time_set_time` 设置时钟。
- **04:16 第二轮时间构建成功（11m45s）/ 04:16:33 安装**（最终 APK `4251...`）：3 次冷启动验证通过：
  - R1：host 04:17:48→guest 04:17；host 04:18:54→guest 04:18；R2：04:19:55→04:19，04:21:01→04:21；R3：04:22:09→04:22，04:23:15→04:23；**均无日期/时间弹窗，直接进功能表，时间与宿主本地时间一致并走时**；日志含 `skipping first-use startup component: using host clock`。
  - 待机界面日期 `12/20/2026 Sun`、时间 04:29 与宿主一致（`spot53_out2.png`）；说明 `init.cpp` 用 `get_current_utc_offset()` 取宿主 +8 时区生效。
  - 抽查 07（重要说明→退出回功能表）、29（标记→退出回功能表）通过；53 可进入设置、退出到待机/功能表路径（无卡死），`spot53_out.png` 一度仍为设置、第二次右软键到待机，随后用中心键重开；记录为“进入/退出正常，退出落点为待机而非功能表（与设置应用行为相关，待说明）”。
  - 数据/固件：SYM.ROM SHA-256 与基线一致 `1b2e64be...`；devices.yml 仍 RM-486；drives/j2me/roms 存在；未卸载/清数据；`report/time_verify/data_integrity.txt`。
- 04:30 `REPORT-3.md`；04:33 `REVIEW-3.md`：TC-8 时间通过、AC-5 通过，但 AC-7 仍 fail（8/5）；PM 规划“打回 2”：只做最终报告，不改代码；04:38 `FINAL.md`（26.8KB，55 项索引/13 项状态/19 项归因/时间/数据/遗留）、`REPORT-4.md`；04:40 `REVIEW-4.md` 仍 fail（AC-7 未过）；04:40 打回次数达上限 3 次 → 框架触发 **反思重试（capReflections=1）**。
- **04:42 框架以“用户口吻”注入反思消息**（并非真实用户输入）：“怎么回事？试了 3 次都不行，有这么难吗？…是不是你的方向有问题？反思一下，输出一份新的方案。方案写好之后，重新开一个开发会话，再试一次。”——这是框架的“打回上限与反思重试”机制（`user_cap_reflect.md`），界面上显示为“你/user”，需在测试报告中注明与真实用户消息区分。
- **04:45 PM 反思结论（关键流程发现）**：反复打回的根本原因是**流程/验收口径错位**——用户已接受“8 项通过、5 项遗留、19 项未复测”，但执行清单第 2 步的验收仍是 AC-7（要求 13/13 全部通过），因此每轮必失败，反复改报告也无法推进。新方案：重排清单为 3 步（第 2 步验收改为 AC-5/AC-10“卡死收口与最终报告完整、8/5 如实列明”；第 3 步“最终 APK 真机抽查回归与时间/数据保护核对” AC-6/8/9）；不再修 5 项；换新 dev 会话只做最终 APK 抽查（31/43/46/47/49）与报告证据边界；之后独立测试与交付。
- **04:53 用户提醒**：执行清单改了但 `ACCEPTANCE.md` AC-7、`TESTS.md` TC-7 仍写 13/13；独立测试按 TESTS 会再失败。→ PM 04:53:54 同步更新 ACCEPTANCE/TESTS：
  - AC-7：按用户确认收口口径记录最终状态——通过 8 项、未通过/部分 5 项（09/38/45/24/28）；未解决项如实列遗留；不得写成已修复或宣称 13 项全部通过。
  - TC-7：标题改为“用户确认后的收口范围”，预期 8 项通过、5 项列为未通过/部分并遗留；加“范围调整说明：用户明确接受 5 项如实列遗留，不得再按 13/13 全部通过作为通过条件”。
  - AC-8/TC-8 保持严格：3 次重启不弹日期/时间 + 时间正确、持续走时、与手机偏差合理。
- 观察：这一轮暴露两个流程问题：①“用户接受部分结果”后未同步更新验收/测试用例，导致检查/独立测试仍按旧 AC 循环打回；②框架反思机制用“用户口吻”注入消息，容易与真实用户指令混淆（报告须区分）。

## 8. 最终交付与用户侧独立复验（05:18–05:35）

- **05:18:34 `report/TEST-1.md`：独立测试通过**（TC-1~TC-10；TC-7 按调整后“8 通过/5 遗留”口径、TC-8 严格 3 次冷启动；测试只写报告；实看截图、核对日志/SHA/包信息；做 1 次冷启动 05:15，`report/shots/cold_start_check.png`，功能表 05:15 与设备一致、无弹窗）。
- **05:19:26 交付完成**（`state.status=delivered`；执行清单 3/3；`DELIVERY.md`；`REVIEW-1/5/6` 通过，`REVIEW-2/3/4` 不通过、capReflections=1）。**05:20:36 PM 最终汇报**：交付 8 项卡死修复 + 时间修复 + 3 次冷启动验证 + 固件/数据完整；已知遗留 09/38/45/24/28；19 项非卡死未在最新 APK 复测；31/43/46/47/49 证据来自修复集 APK，最终 APK 仅抽查 07/29/53。
- **最终 APK**：`4251581322c3780a2d2d4602aa5c3bfae540cf8d3b3e6b62d6dd2d5152c423e6`；设备 `lastUpdateTime=2026-12-20 04:16:33`、`versionCode=12/0.1.0`、`firstInstallTime=2026-11-14 19:27:21` 未变；安装为 `install -r`、无 uninstall/pm clear。
- **lead 交付后独立复验**（`lead-final/`，adb 真实触摸/按键 + 截屏）：
  - 冷启动 1：host 05:23:29→画面 05:23（`c1-t1.png`）；05:24:35→05:24（`c1-t2.png`）；无日期/时间弹窗，直接进功能表，走时。
  - 冷启动 2：host 05:27:39/05:28:45→画面 05:28（`c2-t2.png`）；无弹窗、时间一致。
  - 07/29/53/49/31 在最终 APK 上逐个进入→退出回功能表（`07-*`、`29-*`、`53-*`、`49-*`、`31-*`）；43/46/47 仍只有修复集 APK 证据（未在最终 APK 重跑）。
  - 24/28 在最终 APK 仍卡死：24 in/out 均 58,255B 相同（收音机界面）；28 in/out 均 98,658B 相同（许可证标题叠网格）；需 force-stop；与团队结论一致。
  - 数据/固件：ROM SHA-256 `1b2e64be...fa5fd307` 与基线一致；devices.yml 仍 RM-486/epoc93fp2/N00/machine-uid 536956370；data 下 cache/devices.yml/drives/j2me/roms 均在；`lead-final/data-integrity.txt`。
  - 工作区：42 files changed、+3343/-429、4 项未跟踪（diagnostics.h/cpp、secenv 目录）；未提交；`TASK27_DIAG_ENABLED=false`；设备最终停在功能表（`restored-menu.png`，05:32）；05:35 时 53-out 为功能表。
- **本轮最终口径**：按用户确认的收口范围（8 通过/5 遗留、19 未复测、时间严格通过）→ 通过并交付；按原 AC-7（13/13）→ 不通过/未全部解决。交付摘要 `DELIVERY.md` 的“打回次数 0”是重排后计数，实际 REVIEW-2/3/4 不通过 + 反思 1 次。
- 评测文档产出：`docs/EKA2L1-N86-全流程验收测试报告.md`（最终报告，439 行）、`docs/testcases/EKA2L1-N86-全流程验收-测试用例.md`（专项，E-01~E-10）、统一清单新增 AA 组 T-AA01~T-AA08 与专项索引行。
- **共性观察**：多个已退出应用图标持续显示绿色转圈；多个应用「点开后无任何界面变化」或「转圈后未进入」；已确认 07（SIGSEGV）、09（SIGABRT length_error）为真正崩溃。开发按“卡死/崩溃”与“打不开/无响应（非卡死）”两类分别记录；待完整清单汇总后定性。
- **推进方式**：开发用 `_traversal_run.py`（D-pad 移动 + 中间 OK 键 + 右侧软键退出 + 截图/日志）逐批执行；每批 3–8 项，遇异常即停下人工确认。`_traversal_run.py` 及证据均在项目/任务目录中（属临时测试工具，后续需清理或说明）。
