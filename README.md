# Calicat 插件（agent2api-wasm-calicat）

> 详细接口/抓包/实现/验收记录：`/home/luo/dsh-workspace/插件文档/calicat-接口与实现记录.md`

- provider：`calicat`（label「Calicat」，order 235，`provider_category: web`）
- 上游：`https://www.calicat.cn`；门户接口 `/api/v1/account/*`、`/api/v1/user/account`、`/api/commerce/wallet`、`/ai/core/useCount`；对话 `/ai/v2/core/conversation`（私有 SSE）；模型 `/ai/v2/models`
- 登录：① 手机验证码 / 注册（`login.sms.v1`；先 `type=signup` 发码，新手机号走 `/api/v1/account/signup`，已注册手机号返回 200025 后回落 `type=login` 登录）② 账号密码（api 表单）③ 粘贴网页登录令牌（约 15 天，无续期）
- 对话：私有 SSE 翻译为 OpenAI chunk（含 `reasoning_content`）；无原生 tools，用 SDK `ToolBridge` 文本工具模拟；`reasoning_effort` 映射到模型 `reasoningCode`
- 构建：`cd .. && CARGO_TARGET_DIR=$PWD/target RUSTC=/usr/bin/rustc PATH=/usr/bin:/bin node build.mjs calicat`
- 改版本号：`pack.json.version` 必须 +1；装完同步云盘 `Agent2API插件/calicat/` 与 `_backup/plugins-calicat-20261224/`
