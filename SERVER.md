# 在本机调用仓库中的开票函数

这个示例把 [仓库应用](examples/warehouse/src/app.deep) 接到一个仅限本机的 HTTP 入口。Deep 负责解析明细、校验数量、计算预留款和组织结果。Rust 宿主负责仓库身份、网络、请求大小与生命周期。每次调用都通过 `Repository::invoke` 执行固定版本 `v0` 的 `app.invoice`，没有命令行拼接，也没有对外暴露项目编辑接口。

## 直接运行发行包中的程序

在解压后的发行目录打开 PowerShell 7。根目录已有配套的 `deep.exe` 和 `invoice_server.exe`，无需安装 Rust。自动验证需要 Python 3。

```powershell
python -B experiment/server_verify.py --exe ./deep.exe --server ./invoice_server.exe
```

## 从源码重建并验证

在发行目录打开 PowerShell 7。以下命令使用 Cargo 默认的输出目录和当前工具链的本机目标，需要 Rust、对应的链接器和 Python 3。Rust 依赖随包提供，Python 只用标准库。

```powershell
cargo build --locked --offline --release --example invoice_server --bin deep
python -B experiment/server_verify.py --exe ./target/release/deep.exe --server ./target/release/examples/invoice_server.exe
```

如果已经有配套的两个程序，可直接用 `--exe` 和 `--server` 指向实际文件。使用自定义 Cargo 目标时，请在 `release` 上一级加上对应目标目录。追加 `--out invoice-result.json` 可写入一个新文件。

[复验脚本](experiment/server_verify.py)先用 `pkg build` 在临时目录按锁文件构建四包工程，再从新建仓库的第一份清单读取项目摘要。脚本验证错误摘要和两个无效连接数都会阻止启动。正式运行时，脚本读取操作系统分配的本地端口，检查 123 次连接，并在结束时确认进程已退出。临时仓库随后清理。

| 用例 | 次数 | 检查方式 |
|---|---:|---|
| 正常开票 | 100 | 独立计算原价、十分之一预留款与可用金额，逐字段比对结果，包括 Unicode、边界金额和零价 |
| 输入业务错误 | 7 | HTTP 200，Deep 成功返回 `Result.err`，逐项核对原因 |
| 格式、来源、超时及运行限制 | 15 | 核对错误状态与 JSON，包括不完整请求体、错误 Host、跨源标记、重复长度、过大输入和无效 UTF-8 |
| 发布版本变化 | 1 | 通过独立的本地 CLI 在临时项目发布 v1，旧会话拒绝继续服务。脚本最后复核 v0 的原始验收证据 |

`response_median_ms` 和 `response_p95_ms` 统计前 107 次本地请求。每次新建 TCP 连接，包含客户端、系统调度、等待接入、仓库读取、双后端执行和 JSON 解码。拒绝用例含一次故意触发的两秒超时，未纳入这两项统计。

## 手动开一次发票

服务端在初始化后最多等待 30 秒。先备好第二个 PowerShell 窗口，再在第一个窗口用新目录创建演示项目。

```powershell
$deep = './deep.exe'
& $deep pkg build examples/warehouse invoice-demo v0
$pin = (& $deep log invoice-demo | ConvertFrom-Json).history[0].release
./invoice_server.exe $deep invoice-demo $pin 1
```

[服务端](examples/invoice_server.rs)先以 `Repository::open_pinned` 核对身份，要求最新版本为 v0，重新执行 `audit`。成功后输出一行 JSON，里面有实际端口号 `port`。第二个窗口运行以下命令，按提示输入该端口。请求一次后服务端退出。

```powershell
$port = Read-Host '输入 port'
curl.exe --noproxy "*" --http1.1 -H "Content-Type: text/plain; charset=utf-8" -H "X-Deep-Client: invoice" --data-raw "widget|3|1250" "http://127.0.0.1:$port/invoice"
```

响应的 `version` 应为 `v0`，`backend` 为 `verify`。其中 `value` 字段如下，金额单位为分。

```json
{"ok":{"sku":"WIDGET","quantity":3,"gross":3750,"reserve":375,"available":3375}}
```

## 支持范围

- 绑定 `127.0.0.1` 和系统随机端口，不提供用户自选监听地址。按顺序处理连接，同一时刻仅执行一次调用。启动指定 1 至 256 次连接，拒绝的连接也计数。每次连接只处理一条消息，然后关闭。连续 30 秒没有新连接时自动结束。
- 只接受 `POST /invoice HTTP/1.1`。Host 必须精确匹配监听地址和端口。需要 `X-Deep-Client: invoice`、`Content-Type: text/plain; charset=utf-8` 及一个十进制 `Content-Length`。拒绝浏览器 Origin、Referer、Sec-Fetch 头、跨源预检、未知头、重复头与分块传送。
- 请求头与正文各最多 4,096 字节。正文是一行无控制字符的非空 UTF-8 文本，格式为 `SKU|数量|单价分`。读取总时限约两秒，套接字写入超时两秒。状态码 400、403、404、408、413、415 对应请求格式、来源或标记、入口、超时、大小和媒体类型问题。Deep 调用错误统一返回 422，避免向网络客户端发送路径、源码与诊断细节。
- 这是单用户本地开发示例，只实现上述 HTTP 子集。没有身份认证、TLS 或多租户隔离。同机进程能发出符合要求的请求，自定义头不具有认证能力。不要转发到外部网络，也不要传入敏感数据。演示从刚刚创建的项目取得摘要，长期部署应由受信任宿主另存并验证项目身份和最新批准版本。
