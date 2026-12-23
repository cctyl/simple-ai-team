# AI 团队 · 安卓端

`android/` 是 ai-team 的原生安卓客户端（Kotlin + Jetpack Compose，minSdk 26）。
它复用网页端的 `/api`，不改后端协议；后端只需要默认监听 `0.0.0.0`（本仓库已改）。

## 功能

- 工作区切换：顶栏胶囊切换工作区，也可以直接输入电脑上的项目目录打开新工作区。
- 新建会话：弹窗里明确显示并可选目标工作区，默认当前/最近使用的工作区，不会悄悄建到别处。
- 会话列表：按工作区/状态筛选，显示进行中的任务、演员与已运行时长。
- 聊天：完整聊天记录、Markdown 渲染、草稿保留、乐观发送气泡。
- 进入会话默认停在最新消息底部；右侧「我发过的话」坐标条按用户消息从底部堆叠，点击跳转并短暂预览。
- 停止与发送：运行中可停止 PM 回复或开发长任务；停止即回空闲，不删文件。
- 模型与 Agent：会话内随时改 PM / 开发 / 测试的模型；会话未执行时可换 CLI。
- 当前流转角色：顶部步骤条（讨论 → 文档 → 开发 → 检查 → 交付）+ 实时状态文案。
- 执行清单：有清单时步骤条右侧显示「清单 x/n」入口胶囊；点开全屏清单页看进度条、当前步、逐步验收标准/状态/证据，进行中可手动结束清单。
- 轨迹：时间线分页、阶段分组、工具调用详情弹窗。
- 角色窗口：PM / 开发 / 测试三角色按轮折叠轨迹，首屏走 `/turns` 分层接口（3 轮摘要），展开按需取该轮步骤、点步骤按偏移取详情；本地 `files/role-feed-cache/` 持久缓存会话记录，重进秒开后再增量刷新。
- 完整聊天记录：菜单里的全量记录视图，含系统事件与报告快照，可复制。
- 连接设置：可改服务地址、测试连通性；支持深色模式。
- 任务通知：交付 / 出错 / 停止 / 反思重试到上限需要接管时发系统通知（Android 13+ 启动时申请通知权限）。
  App 在后台/未运行时不实时推送，下次打开时把漏掉的事件补发出来。

## 构建 Debug

```powershell
cd android
$env:JAVA_HOME="D:\soft\jdk-17.0.21.0.2+1"
.\gradlew.bat assembleDebug
```

产物：`android/app/build/outputs/apk/debug/app-debug.apk`

安装到已连接的设备：

```powershell
adb install -r android\app\build\outputs\apk\debug\app-debug.apk
```

## 构建 Release（已签名）

直接双击仓库根目录的 [`build-release.bat`](../build-release.bat)，或命令行执行：

```powershell
build-release.bat /nopause
```

脚本纯英文提示、会设置 JDK 17 并调用 Gradle Wrapper，跳过 lint：

```text
android\gradlew.bat assembleRelease -x lint -x lintVitalRelease
```

签名配置：

- 脚本读取未入库的 `android/signing.properties`（可从 [`signing.properties.example`](signing.properties.example) 复制）。
- 密钥文件与口令都不进仓库；`.gitignore` 已排除 `android/signing.properties` 与 `android/app/*.jks`。
- 当前本机配置使用仓库外的 `D:/project/android-gradle-build/test.jks`，alias `key0`。
- 产物：`android/app/build/outputs/apk/release/app-release.apk`（已签名）。

Release 使用测试密钥，与 Debug 默认签名不同。直接覆盖安装会报 `INSTALL_FAILED_UPDATE_INCOMPATIBLE`，
需要先卸载 Debug 包（会清掉 App 本地数据），再安装 Release：

```powershell
adb uninstall com.aiteam.mobile
adb install android\app\build\outputs\apk\release\app-release.apk
```

## 连接后端

后端默认监听所有网卡：

```powershell
cd backend
cargo run -- serve --port 8787            # 监听 0.0.0.0
# 只允许本机：cargo run -- serve --port 8787 --host 127.0.0.1
```

手机与电脑连同一个 Wi-Fi 时，在 App 的「连接设置」里填：

```
http://<电脑局域网 IP>:8787
```

后端启动日志会打印 `[服务] 局域网 http://…`，直接抄这个地址。默认值在
`app/build.gradle.kts` 的 `DEFAULT_BASE_URL`，可按自己的网络改。

常见问题：

- 连不上先确认 Windows 防火墙放行该端口（入站规则，TCP）。同一 Wi-Fi 下
  手机能访问电脑、电脑能访问手机是两回事，防火墙默认只挡入站。
- 用 USB 调试时可以不依赖局域网：先执行
  `adb reverse tcp:8787 tcp:8787`，App 里填 `http://127.0.0.1:8787`。
- 电脑有多个网卡时用与手机同网段的那个 IP。

## 目录

```
android/app/src/main/java/com/aiteam/mobile/
├── MainActivity.kt / AppRoot.kt    入口与根状态
├── AppViewModel.kt                 唯一状态持有者（列表、当前会话、轮询、动作）
├── TimeFmt.kt                      时间解析与展示
├── Notifications.kt                任务终态系统通知（渠道、点击回到 App）
├── data/Api.kt                     /api 客户端与 DTO
└── ui/
    ├── theme/Theme.kt              飞书风格色彩/字体令牌
    ├── Common.kt                   状态映射、步骤条、Markdown、通用组件
    ├── SessionsScreen.kt           工作区、会话列表与新建会话
    ├── ChatScreen.kt               顶栏、步骤条、聊天/轨迹、输入区
    └── Sheets.kt                   工作区、Agent/模型、连接设置、完整记录、停止确认
```

设计约定：手机宽度优先（360–430dp），单列信息流，底部弹层承载二级操作；
主色 `#3370FF`，中性灰层级靠留白和细边框区分，状态色只用于运行/警告/失败/交付。
