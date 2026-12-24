# Owner 如何签署提案

Deep 只接收公钥和签名。生成密钥与签署文件由 Owner 在可信 Windows 账户中单独完成。请将这两个脚本放在 Agent 无法替换的目录，从可信副本运行。以下命令假定当前目录是受信任的发行包根目录，使用 Windows PowerShell 5.1 或 Windows 上的 PowerShell 7。

## 1　生成密钥并保留公钥指纹

以下示例用 `D:\OwnerVault` 表示 Owner 可独占访问的现有目录。请替换为本机的实际路径。两个输出文件都必须尚未创建。

```powershell
$vault = 'D:\OwnerVault'
& .\owner\New-DeepOwner.ps1 -PrivateKey "$vault\owner.dpapi" -PublicKey "$vault\owner.pub"
```

记录打印的公钥 SHA-256，离线保留一份。可以把 `owner.pub` 复制给受信任的项目初始化者，初始化时使用 `deep init DIR LABEL --owner PUB`。将公钥和项目基线保存在独立可信位置，后续审批应核对它们。

私钥文件使用当前 Windows 账户的 [DPAPI](https://learn.microsoft.com/en-us/dotnet/api/system.security.cryptography.protecteddata?view=netframework-4.8.1) 保护。拥有同一账户权限且能够读取此文件的程序也可能解密。请让 Agent 使用不同账户或机器，避免将 `owner.dpapi` 放入项目、共享同步目录或发行包。保留可恢复的账户环境，单独复制密钥文件到其他账户通常无法使用。

## 2　审阅并签署一份提案

在可信副本中生成或核对 `deep propose` 或 `deep propose-lift` 的输出。核对项目、当前基线、新版本、操作对象与候选源码。尤其要检查候选验收用例是否确实覆盖业务要求。签名只证明这份提案获得授权。若对方给出一组哈希，需要用自己审阅过的文件独立复算。

以下假定已审阅的文件保存在 `$vault\reviewed.proposal`。核对内容时同时记录其 SHA-256。签名时传入上一步保存的值，可在读取文件后检查字节是否改变。

```powershell
$proposal = "$vault\reviewed.proposal"
$bytes = [IO.File]::ReadAllBytes($proposal)
$sha = [Security.Cryptography.SHA256]::Create()
try {
    $reviewedHash = [BitConverter]::ToString($sha.ComputeHash($bytes)).Replace('-', '')
} finally {
    $sha.Dispose()
}
$reviewedHash
[Text.UTF8Encoding]::new($false, $true).GetString($bytes)
```

确认上述内容与独立检查结果一致后，另行运行以下命令。

```powershell
& .\owner\Sign-DeepProposal.ps1 -PrivateKey "$vault\owner.dpapi" -Proposal $proposal -Signature "$vault\approval.sig" -ExpectedSha256 $reviewedHash
```

将 `approval.sig` 交给发布控制器，用于相应的 `deep rebaseline` 或 `deep unrevoke`。脚本对文件原始字节签名，改换行、BOM 或编码都会改变签名所覆盖的内容。脚本不解析提案语义，避免为其他协议或来历不明的文件使用此密钥。

## 3　验证格式和失败处理

- 公钥为 72 字节的 [Windows CNG ECC 公钥](https://learn.microsoft.com/en-us/windows/win32/api/bcrypt/ns-bcrypt-bcrypt_ecckey_blob)，采用 ECDSA P-256，头部为 `ECS1` 和小端长度 32。
- 签名使用 SHA-256 与 ECDSA P-256，按 IEEE P1363 编码为 64 字节。运行时通过 [BCryptImportKeyPair](https://learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptimportkeypair) 导入公钥，通过 [BCryptVerifySignature](https://learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptverifysignature) 验证签名。
- `E_OWNER` 表示公钥或系统提供程序未通过检查。`E_SIGNATURE` 表示提案摘要或签名未通过检查。先核对是否选对 Owner、提案和当前版本，再决定是否重新审批。
- 所有输出文件以新建模式写入。若遇到文件重名，选择新名字。不要覆盖既有私钥、签名或审阅记录。
