# FineDesk 零知识盲信箱服务端（`finedesk-relay`）

极轻、无数据库、无账号、阅后即焚的 8 位短数字码盲信箱服务端。  
**服务端从不接触任何明文密码、Tailscale 密钥、8 位数字码明文或远程桌面视频流**，只负责暂存 ≤ 4 KB 的 `Argon2id + AES-256-GCM` 密文铁盒（默认 5 分钟过期，单次读取即销毁，按 IP 限流防猜号）。

提供三种完全兼容同一 HTTP 协议（`v1`）的一键部署形态：

---

## 协议接口（v1）

- `GET /v1/health` → `200 OK` `{ "status": "ok", "service": "finedesk-relay", "version": 1 }`
- `PUT /v1/mailbox/{slot_id}` → 存入加密信封（`slot_id` 为 64 位小写 hex，`Body <= 4096 B`，返回 `201 Created`）
- `GET /v1/mailbox/{slot_id}` → 原子读取并**立即销毁**（存在返回 `200 OK`，不存在/已过期/已被取走返回 `404 Not Found`）
- `DELETE /v1/mailbox/{slot_id}` → 主动撤销未领取槽位（`204 No Content`）

---

## 形态 A：Cloudflare Worker + KV（推荐，0 元服务器费）

适合拥有免备案小域名的个人与开源社区部署（免费版 10 万次请求/天、1,000 次写/天、1,000 次删/天，超额自动拒绝绝不扣费）。

```bash
cd server/finedesk-relay/cloudflare-worker
npm install
npx wrangler login
npx wrangler kv namespace create MAILBOX_KV
# 将返回的 id 填入 wrangler.toml 中的 MAILBOX_KV id
npx wrangler deploy
```

部署完成后在 Cloudflare 后台 → Workers → Settings → Domains & Routes 绑定你的自定义域名（如 `https://relay.example.com`），填进 FineDesk 即可国内无代理直连。

---

## 形态 B：腾讯云 EdgeOne Makers / Pages（0 元免信用卡）

适合零成本体验：

1. 在 EdgeOne Makers / Pages 新建项目并上传 `server/finedesk-relay/edgeone-makers/` 目录；
2. 在项目设置 → **KV Storage** 中创建并绑定一个命名空间，变量名填 `MAILBOX_KV`；
3. 部署后复制项目分配的 HTTPS 域名（或绑定的自定义域名）填入 FineDesk 即可使用。

---

## 形态 C：单文件 Rust + Docker（国内轻量机 15ms 极速直连）

纯内存运行（约 5 MB 内存占用，不写磁盘、不打印任何隐私日志），阿里云 99 元/年 ECS 等任何 Linux 主机可直接运行：

### Docker 一行启动
```bash
cd server/finedesk-relay/rust-server
docker build -t finedesk-relay .
docker run -d --name finedesk-relay --restart unless-stopped -p 8787:8787 finedesk-relay
```

### 或直接编译原生二进制
```bash
cd server/finedesk-relay/rust-server
cargo build --release
./target/release/finedesk-relay-server
```

常用环境变量：
- `FINEDESK_RELAY_BIND`：监听地址（默认 `0.0.0.0:8787`）
- `FINEDESK_RELAY_GET_RPM`：单 IP 每分钟最多取件次数（默认 `5`）
- `FINEDESK_RELAY_PUT_RPM`：单 IP 每分钟最多存件次数（默认 `10`）
- `FINEDESK_RELAY_MAX_SLOTS`：内存最大并发槽位上限（默认 `10000`）
- `FINEDESK_TRUST_PROXY`：若前置 Nginx/Caddy 反代，设为 `true` 以读取 `X-Real-IP` / `X-Forwarded-For`
