# Calicat Agent2API 插件（agent2api-wasm-calicat）

把 [Calicat（卡里猫）](https://www.calicat.cn) AI 设计协作平台接入 Agent2API：支持手机验证码注册/登录（内置邀请码）、账号密码登录与登录令牌导入，流式对话（含推理）、模型目录与积分额度查询。

## 功能

- **登录**：
  - 手机验证码登录 / 注册：插件先按注册场景发码；新手机号自动走注册接口（携带内置邀请码，双方各得 300 Credit），已注册手机号自动回落登录发码；
  - 账号密码登录（密码只用于本次登录，不保存）；
  - 粘贴网页登录令牌（`eyJ...` JWT，约 15 天有效，无自动续期）。
- **模型目录**：从 `/ai/v2/models` 读取 13 个对话模型（deepseek / minimax / doubao / mimo / kimi / glm / Hy4 等），列出上下文长度、最大输出与支持的推理档位。
- **对话**：走 Calicat 私有 SSE 接口 `/ai/v2/core/conversation`，插件把事件翻译成标准 OpenAI 流式块（含 `reasoning_content`）；`reasoning_effort` 会按模型支持的档位映射为 `reasoningCode`。上游没有原生 function tools，插件用文本工具模拟（`toolCallEmulated`）。
- **用量**：读取 `/api/commerce/wallet`（每周 500 免费积分）与 `/ai/core/useCount`（免费对话次数）。

## 账号与登录

1. 在 Agent2API「账号 → 添加 Calicat 账号」，选择「手机验证码登录 / 注册」；
2. 填手机号获取验证码并输入，新手机号会自动注册并绑定插件内置的邀请码；
3. 也可选择「账号密码登录」，或粘贴网页登录令牌兜底。

## 构建

```bash
cargo build --release --target wasm32-unknown-unknown
# 将 target/wasm32-unknown-unknown/release/agent2api_wasm_calicat.wasm 重命名为 calicat.wasm
# 与 pack.json、wasm.json、assets/ 一起打平压缩为：
#   agent2api-wasm-calicat-<version>-wasm32-unknown-unknown.zip
```

## 安装

- Agent2API 面板：**插件 → 更多操作 → 从文件安装**，选择 Release 里的 zip；
- 命令行：`curl -X POST http://<网关>/api/plugins/install -H "Authorization: Bearer <网关 API Key>" -H 'Content-Type: application/zip' --data-binary @<zip>`；
- 或在社区插件目录里搜索 Calicat。

## 说明与限制

- Calicat 的模型是「设计 Agent」：普通闲聊返回很快；设计类提示会触发服务端工具并输出大段 HTML，耗时可能接近 1 分钟；
- 令牌无续期接口，过期后需重新用验证码/密码登录；
- 不支持图片附件上传（模型目录声明 `supportsImages: false`）；
- 仅供个人自用，请遵守 Calicat 的服务条款，凭证不要公开分享。
