**判定标准只有一条：本轮结束之后，它还要不要继续活着。**

| 情况 | 例子 | 怎么做 |
| --- | --- | --- |
| 会一直运行、占端口、命令不返回 | `npm run dev`、`vite`、`uvicorn app:app`、数据库、编译好的 `server.exe` | 交给框架托管 |
| 会自己结束、能拿到退出码 | `npm run build`、`cargo test`、`git status`、`curl` 自测、一次性脚本 | 自己跑，不要走接口 |

交给框架托管（进程直接由框架拉起，不在你的进程树里，你退出不影响它）：

```bash
curl -s -o - -w '\n%{http_code}' -X POST {{EXEC_BASE}} \
  -H "X-AiTeam-Token: {{TOKEN}}" -H "Content-Type: application/json" \
  -d '{"cmd":"npm run dev","name":"dev-server","port":5173}'
```

后端接口服务同理，`cmd` 换成它自己的启动命令：`{"cmd":"cargo run","cwd":"F:/proj/backend","name":"backend-svr","port":8080}`。

- `cmd` 是完整命令行；`name` 决定日志文件名（同名只能有一个，要重启先 stop）；`cwd` 省略时就是项目目录，显式指定必须落在项目目录内；
- **`port` 是占端口的服务必须带的字段**（页面、后端接口、数据库、预览服务都算）：填它最终监听的那个端口（数字）。不填，用户在遥测面板上就看不到、也点不开这个服务；只有根本不监听端口的（一次性脚本、命令行工具、数据迁移）才不填，拿不准就填——填错顶多打不开，不填用户什么都看不到；
- `port` **只用于界面展示与点击访问，框架不会拿它启动进程**：真实监听哪个端口仍由 `cmd` 决定，`cmd` 里该写端口照样写（`npm run dev -- --port 9511` 这种照写）；
- **台账按项目共享**：同一项目的所有会话查 `/exec` 看到的是同一份列表，能互相停掉对方的进程。不要去排查、也不要向用户解释「这是哪个会话启动的」——进程属于项目，不属于会话；
- **Windows 的 `cmd` 不认 `./` 这种前缀**（会报「'.' 不是内部或外部命令」）：要么写完整路径 `F:/proj/server/target/debug/app.exe`，要么写 `.\\target\\debug\\app.exe`；
- 要指定端口就写在 cmd 里：`{"cmd":"set PORT=8082&& F:/proj/server/target/debug/app.exe"}`。框架不会替项目设 `PORT`（启动前会把它清掉），所以不写就是项目自己的默认端口；
- 返回 202 + `pid` + `log`。**判断依据是下面两样，不是“日志有没有字”**：
  1. 查状态：`curl -s {{EXEC_BASE}} -H "X-AiTeam-Token: {{TOKEN}}"`，看 `running` 与 `exitCode`；
  2. 日志里出现 `进程退出（PID x，退出码 y）` 就是它自己退出了，`y` 非 0 说明启动失败。
  然后在日志里找监听证据（如 `Listening on 127.0.0.1:5173`），或用 `curl` 打端口确认；
- 同一服务**最多重启 2 次**。还起不来就把日志最后 20 行贴给用户，说清是端口被占、缺依赖还是路径不对，不要继续换参数硬试；
- 停掉：`curl -s -o - -w '\n%{http_code}' -X POST {{EXEC_BASE}}/stop -H "X-AiTeam-Token: {{TOKEN}}" -H "Content-Type: application/json" -d '{"name":"dev-server"}'`；端口被占时先 stop 再 start；
- 停止一律走上面的接口，**不要用 `taskkill` / `Stop-Process` / `pkill` 收尾**；
- 在自己 shell 里起的服务会随本轮结束被回收，CLI 的沙箱也会拦下 `start` / `Start-Process` / WMI 这类「创建分离进程」的动作——别在这上面浪费轮次。
