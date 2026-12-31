# Calicat 插件（agent2api-wasm-calicat）

接入 Calicat（卡里猫，`https://www.calicat.cn`，ProcessOn 旗下 AI 原型/需求设计协作平台）到 Agent2API 网关。

## 能力
- **登录**：① 手机验证码登录/注册（`login.sms.v1`，声明腾讯 TCaptcha 人机验证弹窗能力 `login.captcha.tcaptcha.v1`，发码前由网关弹出验证小窗，完成后自动继续发码，自动区分注册码与登录码）② 账号密码 ③ 直接粘贴网页 JWT 令牌。
- **流式对话**：上游私有 SSE（`/ai/v2/core/conversation`）翻译为 OpenAI `chat.completion.chunk`（含 `reasoning_content`）；无原生 function tools，内置 SDK `ToolBridge` 文本工具模拟；`reasoning_effort` 自动映射为模型 `reasoningCode`。
- **模型目录**：动态拉取 `/ai/v2/models`（非 ACTIVE/字段随上游），缓存推理档位（10 分钟），并同步 `contextLength` / `maxTokens` 上限。
- **额度查询**：每周免费积分进度（`GET /api/commerce/wallet`）+ 免费对话次数（`GET /ai/core/useCount`）。
- **令牌失效识别**：上游 HTTP 401/200 业务码 `100015`、`100018` 统一归为 `calicat_token_expired`（HTTP 401），提示重新登录。

## 0.1.6 更新（2027-01-01）
- **支持面板短信登录人机验证弹窗**：Calicat 上游发码接口 `phoneCode` 已强制腾讯 TCaptcha（不带 `ticket`/`randStr` 返回业务码 `400010`「请先完成人机验证」）。
- 登录方式 0 的 `sms.challenge` 声明 `{"type":"tcaptcha","appId":"195353552","region":"cn"}` 并在 `wasm.json` 声明 `login.captcha.tcaptcha.v1`：用户点「获取验证码」时网关自动弹出腾讯验证码小窗，做完后携带 `{ticket, randstr}` 回调 `login.sms.send`。
- 发码请求拼接 `ticket` 与 `randStr`（驼峰，URL 编码）；已注册手机号先 `type=signup` 返回 `200025` 后复用同一 ticket 改发 `type=login`（实测同一 ticket 可直接复用，用户只需做一次验证）。
- 若上游仍返回 `400010`/人机验证错误（如 ticket 已核销），插件返回动态 `status:"captcha"`（不带 message 字段以符合宿主严格反序列化）让网关重新弹出验证小窗，且不占用 60s 重发冷却。
- 版本升 `0.1.6`；已通过 10 个单测与网关端到端实测（弹窗验证 → 发码 `sent:true` → 收码 → verify 登录 200 自动合并原账号）。

## 0.1.5 更新（2026-12-31）
- **修复上游会话强制校验 `fileId` 导致对话全部失败**：上游升级到 2.6.1 后，`POST /ai/v2/core/conversation` 传旧版 `fileId: "0"` 会返回 SSE `conversation.error` `AI_FILE_UNAVAILABLE`（「请在 Calicat 文件中使用 AI」）。现对齐官网首页流程，先调 `GET /api/v1/account/guestInit` 获取有效 `fileId` 放入请求头；因该接口非幂等（每次会新建文件），结果按账号缓存复用 7 天，遇到 `AI_FILE_UNAVAILABLE` 时自动强制刷新文件 ID 并在尚未输出内容前有界重试一次。
- **`AI_FILE_UNAVAILABLE` 错误归类**：映射为 HTTP 400 + `code: calicat_ai_file_unavailable`，不再当作上游 502 故障。
- **版本请求头**：`version` 从 `2.4.4` 更新为官网当前 `2.6.1`。
- **仓库可独立编译**：内嵌 `sdk/`（`agent2api-wasm-sdk`）并改用 `path = "sdk"`（原 git 依赖指向仓库根无法解析子目录 SDK），提交 `Cargo.lock`，许可证随内置 SDK 统一为 `AGPL-3.0-only`。

## 独立构建
```bash
cargo build --release --target wasm32-unknown-unknown
```
产物位于 `target/wasm32-unknown-unknown/release/agent2api_wasm_calicat.wasm`，配合根目录 `pack.json`、`wasm.json`、`assets/` 打包为 zip（zip 根层直接放清单与 wasm）即可安装到 Agent2API 网关。

## 许可证
AGPL-3.0-only（与内置 `agent2api-wasm-sdk` 一致）。
