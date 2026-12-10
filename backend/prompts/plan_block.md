# 执行清单

进度：{{PLAN_DONE}} / {{PLAN_TOTAL}} 已完成。

{{PLAN_TABLE}}

当前第 {{STEP_ID}} 步：{{STEP_TITLE}}
验收：{{STEP_AC}}
上一步证据：{{STEP_EVIDENCE}}

## 标记完成 / 标卡住

做完（或确认已经做完）当前这一步后，**带证据**标记完成：

```bash
curl -s -o - -w '\n%{http_code}' -X POST {{BASE}}/steps/{{STEP_ID}} \
  -H "X-AiTeam-Token: {{TOKEN}}" -H "Content-Type: application/json" \
  -d '{"status":"done","evidence":["report/REVIEW-3.md"],"note":"一句话说明"}'
```

做不下去就标卡住，写清卡在哪、需要用户做什么：

```bash
curl -s -o - -w '\n%{http_code}' -X POST {{BASE}}/steps/{{STEP_ID}} \
  -H "X-AiTeam-Token: {{TOKEN}}" -H "Content-Type: application/json" \
  -d '{"status":"blocked","note":"缺少真机安装包，需要用户提供"}'
```

清单要改，重新提交**未完成的部分**（已完成的步骤由框架自动保留，编号接着往后排）：

```bash
curl -s -o - -w '\n%{http_code}' -X POST {{BASE}}/steps \
  -H "X-AiTeam-Token: {{TOKEN}}" -H "Content-Type: application/json" \
  -d '{"steps":[{"title":"下一步做什么","acceptance":"AC-2"},{"title":"再下一步"}]}'
```

## 规则

- **一次只推进当前这一步**，不要跳步，也不要把后面几步一起排出来；
- `done` 必须带 `evidence`：路径必须真实存在（相对会话目录或项目目录），框架会校验，不存在直接返回 400；
- 只能标记当前步，跳步会被 409 拒绝；
- 清单还有未完成项时，不许宣告整个任务完成；
- 证据优先用真实文件：报告、截图、命令输出、检查报告（`report/REVIEW-<n>.md`），不要只写「已经做好」。
