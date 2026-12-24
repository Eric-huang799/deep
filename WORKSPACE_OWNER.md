# 多包工作区的签名与按包授权（0.8.0）

一个市场含 `base`、`retail`、`supply` 和 `settlement` 四个包。定价 Agent 只获准改 `base`，更新后仍须经过下游三个包的验收。Owner 撤销授权后，该 Agent 已发布的正确结果可以复验和恢复，但旧权限不会随代码回退而复活。

## 选择工作区模式

| 创建方式 | 权限和发布 |
|---|---|
| `deep ws init DIR v0` | 继续使用可信宿主原来的直接提交方式 |
| `deep ws init DIR v0 --owner owner.pub` | 固定 Owner 公钥和随机工作区身份。从下一版起，每次更改都须经过签名 |
| `deep ws upgrade DIR OLD NEW --owner owner.pub` | 在未签署的 0.4.1 至 0.8.0 旧工作区副本上全图重验、登记 Owner，追加 `deep-w6` 版本并保存原历史 |
| `deep ws policy DIR [VERSION]` | 查看该版本的公钥指纹、授权范围、签名计数和签署原文 |

初次登记和旧版升级由可信管理员操作。应在仓库外记录 `workspace_id`、`owner_sha256`，并另存已发布的最新版本编号和发布摘要。每个独立初始化的工作区都获得不同身份。复制同一已初始化仓库会复制身份，适合备份恢复。若需完全独立的环境，可以先导出源码，再重新登记。

已初始化的 0.7.0 或 0.8.0 普通工作区不允许在同一历史上临时指定 Owner 或换钥。如需迁移，使用 `ws export` 导出到新的目录，保留原仓库，审阅后在新目录用公钥初始化。导出只带源码和图清单，不含原授权和历史。

## 保留已签名的旧工作区（0.6.0、0.7.0）

在副本上用 `deep ws propose DIR owner.pub upgrade.txt upgrade OLD NEW` 生成提案。复核目标、父版本、旧状态和新状态后，按下文签署，再用 `deep ws apply DIR owner.pub upgrade.sig upgrade OLD NEW` 完成升级。只有原 Owner 可以批准全局升级。旧签名历史继续验证，未撤销的授权范围沿用。首次签署的工作区标识保持不变。升级后用 `ws policy` 查签名计数和授权，再用 `ws audit` 核验当前发布。完整的旧版审计仍需留存原程序及其仓库副本。0.7.0 或 0.8.0 签名工作区用 0.9.0 完成升级后得到 `deep-w6` 版本；升级后的仓库旧程序无法打开，旧版本（`deep-w4`/`deep-w5`）的审计请用升级前保留的副本和对应原程序。

## 工作区中的角色

| 操作 | Owner | 持有被授权公钥所对应私钥的一方 |
|---|---|---|
| `grant`、`revoke` | 每次按一个包和一把公钥授权或撤销 | 不允许转授权 |
| `patch`、`merge`、`replace` | 任何包的合法实现变更 | 只可修改获授权的包 |
| `batch` | 多个包的函数体 | 每个目标包都须已获授权 |
| `rollback` | 可恢复整个工程，也可指定包、模块或函数 | 必须指定目标，且目标属于获授权包 |
| `status`、`body`、`show`、`policy`、`export`、`audit` | 只读 | 由宿主控制数据读取权限 |

同一把委派公钥可以持有多个包的权限，同一包也可以授予多把公钥。上限为 4,096 条生效的授权关系。授权约束包的源码变更。一次获准的上游改动可能影响未授权的下游包，这些包仍会按依赖顺序重新验收。若任一检查失败，整笔交易不发布。

两种角色均须遵守已冻结的接口、契约、`checks`、图结构与输出模式。这里的 `revoke` 撤销一把钥匙在指定包上的授权。普通单包项目的源码哈希吊销与基线换代见[普通项目 Owner 指南](OWNER.md)。

## 签署一笔发布

以下 PowerShell 演练使用一个可信测试账户和全新目录。实际部署时，Owner、受托签署方和 Agent 的文件访问权限应分开。控制器只接收公钥、候选文件和签名。Owner 可以保管受托公钥对应的私钥并在检查通过后代签。不要把私钥或可任意签署的命令接口暴露给编辑 Agent。

```powershell
Copy-Item -Recurse examples/market signed-market
.\owner\New-DeepOwner.ps1 -PrivateKey owner.dpapi -PublicKey owner.pub
.\owner\New-DeepOwner.ps1 -PrivateKey pricing.dpapi -PublicKey pricing.pub
.\deep.exe ws init signed-market v0 --owner owner.pub
.\deep.exe ws policy signed-market
```

Owner 先把 `base` 授给定价签署方。提案会以新文件写入指定位置，已存在的文件不会被覆盖。先审阅提案中的工作区、父版本、包名和受托公钥指纹，再执行签名和发布。

```powershell
$g = .\deep.exe ws propose signed-market owner.pub grant.txt grant v0 v1 base pricing.pub | ConvertFrom-Json
Get-Content grant.txt
Get-FileHash pricing.pub
.\owner\Sign-DeepProposal.ps1 -PrivateKey owner.dpapi -Proposal grant.txt -Signature grant.sig -ExpectedSha256 $g.proposal_sha256
.\deep.exe ws apply signed-market owner.pub grant.sig grant v0 v1 base pricing.pub
```

授权动作单独留下 v1 这个历史版本。代码和验收结果均保持不变。定价方据此修改 `base.price.list`。以下候选会将标价从 100 改为 105，最终结算额由 171 变为 181。

```powershell
$p = .\deep.exe ws propose signed-market pricing.pub price.txt patch v1 v2 base.price.list signed-market/list.body | ConvertFrom-Json
Get-Content signed-market/list.body
Get-Content price.txt
$p | Select-Object ok,published,value,validated,state,proposal_sha256
.\owner\Sign-DeepProposal.ps1 -PrivateKey pricing.dpapi -Proposal price.txt -Signature price.sig -ExpectedSha256 $p.proposal_sha256
.\deep.exe ws apply signed-market pricing.pub price.sig patch v1 v2 base.price.list signed-market/list.body
.\deep.exe ws audit signed-market v2
```

Owner 随后撤销委派。可并排检查 v2 的原始授权和 v3 的当前策略。

```powershell
$r = .\deep.exe ws propose signed-market owner.pub revoke.txt revoke v2 v3 base pricing.pub | ConvertFrom-Json
Get-Content revoke.txt
.\owner\Sign-DeepProposal.ps1 -PrivateKey owner.dpapi -Proposal revoke.txt -Signature revoke.sig -ExpectedSha256 $r.proposal_sha256
.\deep.exe ws apply signed-market owner.pub revoke.sig revoke v2 v3 base pricing.pub
.\deep.exe ws policy signed-market v2
.\deep.exe ws policy signed-market v3
```

常驻 `ws serve` 会话也接受 `policy`、`propose` 和 `apply`，命令行内省去 `ws` 及工作区目录。每次请求都会读当前的授权状态。按需使用 `--compact` 可省去签署原文、公钥和签名字节，保留关键指纹。

## 签名覆盖范围和失败处理

- 请求格式为 `ws propose DIR SIGNER.pub PROPOSAL OP BASE NEW ...` 和 `ws apply DIR SIGNER.pub SIGNATURE OP BASE NEW ...`。代码操作的尾部参数与[工作区命令](WORKSPACE.md)一致。授权操作使用 `grant BASE NEW PACKAGE DELEGATE.pub` 或 `revoke BASE NEW PACKAGE DELEGATE.pub`。
- 提案包含工作区身份、实际父发布摘要、依赖图摘要、签署方指纹、动作、指定的基础版本、下一版本、修改目标、回退来源或委派公钥、变更前后状态摘要。每个实际改动过源码的包都会列出修改前后的源码对象摘要。状态还绑定了验收记录。签名使用系统 CNG 的 P-256 ECDSA、SHA-256 和 64 字节 P1363 签名格式。签署的是原始 UTF-8 字节，不能在审阅后改变换行。
- 签署前应在可信环境中审阅候选源码并独立复现提案。只查看摘要无法判断业务正确性。测试脚本生成的一键签名仅用于已知样例。
- `propose` 对候选代码执行双后端验收，`apply` 从请求重新生成结果并验签。未发布提案和失败请求可能留下不可达的内容对象，但不会移动 HEAD。授权动作没有源码变化，只更新授权历史。
- 异步修改的 `merge` 可以引用旧版基础，但签署的一定是与当前父版本合并后的结果。若签署后另一人已发布，原提案不能自动延用。需重新准备、复核、签署。拒绝码包括 `E_STALE`、`E_CONFLICT`、`E_SIGNATURE`、`E_SCOPE` 和 `E_OWNER`。
- 打开签名工作区时会逐版复核签名、历史委派和实际源码的包范围。`ws audit` 还会避开历史索引，检查原始发布链并复验指定版本。签名历史读取成本随版本数和包数增长。旧版工作区的历史执行复核请用原程序和保留的副本。
- 信任边界包括可信本机控制器、已登记的根身份、签署方和受保护的文件系统。不能依赖仓库内自报的根身份抵抗整个仓库被替换，或历史被截断。宿主须限制命令及输入输出路径，拦截对私钥、版本对象、HEAD、缓存和其他项目的非授权读写。本协议不提供多租户隔离、外部时间戳、远程防回放日志或密钥轮换。

## 自动验证

[端到端测试](experiment/ws_owner.ps1)覆盖身份隔离、跨包授权、整批拒绝、错误公钥、候选改变、重放、签名合并、回退、撤销、历史复核和损坏检测。指定 `-OldExe` 可同时验证旧版迁移。指定 `-Large` 会通过 Python 生成 104,373 函数的工程，重算每一包的值，并测试授权一家店、拒绝修改另一家店、签名发布、选择性回退、撤销以及历史验收。大样例的计时仅为单次观测，含提案、测试签名和应用阶段，未计人工审阅。

```powershell
.\experiment\ws_owner.ps1 -Scratch signed-lab -Exe .\deep.exe -OldExe ..\Deep-0.6.0\deep.exe -Large
```

测试目录下会产生一次性测试密钥、签名和测试工程。请使用新建的私有目录，不要复用其中的密钥。
