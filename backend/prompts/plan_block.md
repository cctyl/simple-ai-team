# 执行清单

进度：{{PLAN_DONE}} / {{PLAN_TOTAL}} 已完成。

{{PLAN_TABLE}}

当前第 {{STEP_ID}} 步：{{STEP_TITLE}}
验收：{{STEP_AC}}
上一步证据：{{STEP_EVIDENCE}}

## 当前步做不下去

标卡住（必须写清缺什么、需要用户做什么）：

```bash
curl -s -o - -w '\n%{http_code}' -X POST {{BASE}}/steps/{{STEP_ID}} -H "X-AiTeam-Token: {{TOKEN}}" -H "Content-Type: application/json" -d '{"status":"blocked","note":"缺少真机安装包，需要用户提供"}'
```

标完任务挂起等用户：框架会通知用户、不再催你派活，也不会判停滞；用户给出条件后照常派活即自动解除。（没有执行清单的任务用 `POST {{BASE}}/blocked`，body 同为 `{"note":"..."}`。）

## 清单要改

重新提交**未完成的部分**（已完成的步骤由框架自动保留，编号接着往后排）：

```bash
curl -s -o - -w '\n%{http_code}' -X POST {{BASE}}/steps -H "X-AiTeam-Token: {{TOKEN}}" -H "Content-Type: application/json" -d '{"steps":[{"title":"下一步做什么","acceptance":"AC-2"},{"title":"再下一步"}]}'
```

## 规则

- **完成由框架按检查结论自动标记**，不要调接口打勾；框架不会认你自己声明的完成。
- **一次只推进当前这一步**，不要跳步，也不要把后面几步一起排出来。
- 清单还有未完成项时，不许宣告整个任务完成；全部完成后框架会自动交付。
- 卡住时只标 `blocked`，不要为了绕过去重新提交一份「已完成」的清单。
