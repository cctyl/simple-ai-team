**判定标准只有一条：本轮结束之后，它还要不要继续活着。**

- 会自己结束的（`npm run build`、`cargo test`、`git status`、`curl` 自测、一次性脚本）：自己跑，不要走接口。
- 会一直运行、占端口、命令不返回的（`npm run dev`、`vite`、`uvicorn`、数据库、编译好的 `server.exe`）：交给框架托管，**`port` 必须带**（页面/接口/数据库/预览都算；只有根本不监听端口的才不填）。

```bash
curl -s -o - -w '\n%{http_code}' -X POST {{EXEC_BASE}} \
  -H "X-AiTeam-Token: {{TOKEN}}" -H "Content-Type: application/json" \
  -d '{"cmd":"npm run dev","name":"dev-server","port":5173}'
```

后端同理：`{"cmd":"cargo run","cwd":"F:/proj/backend","name":"backend-svr","port":8080}`。`cwd` 省略时就是项目目录；`name` 同名只能有一个，要重启先 stop。

- 同一服务最多重启 2 次；还起不来就贴日志最后 20 行，说清是端口被占、缺依赖还是路径不对，不要继续换参数硬试。
- 停掉：`curl -s -o - -w '\n%{http_code}' -X POST {{EXEC_BASE}}/stop -H "X-AiTeam-Token: {{TOKEN}}" -H "Content-Type: application/json" -d '{"name":"dev-server"}'`。
- 查状态看 `running` 与 `exitCode`；日志出现 `进程退出（PID x，退出码 y）` 就是它自己退了。
- 不要用 `taskkill` / `Stop-Process` / `pkill` 收尾；自己 shell 里起的服务会随本轮结束被回收。
