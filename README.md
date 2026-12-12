# AutoBackup 开发计划

模块边界、当前缺口和后续迭代顺序见[架构与演进](docs/architecture.md)。

## Android 工程与百度协议联调

本仓库已有 Tauri 2、Vue 3 和 Android Studio 工程。Android 标识为 `com.qiphon.autobackup`，当前工程配置为 Android 7.0（API 24）起。应用启动页已接入百度网盘授权。百度协议实现位于独立的 Rust crate，下一步接入凭据持久化、MediaStore 和后台队列。

开发环境使用 Node.js 24、Rust stable、JDK 21、Android SDK API 37 和 NDK 27.2.12479018。生成的 Android 工程已随仓库提交。

```sh
npm ci
npm run build
cargo test --locked --manifest-path crates/baidu-netdisk/Cargo.toml
rustup target add aarch64-linux-android
npm run tauri android build -- --debug --apk --target aarch64
```

Android SDK 安装后，通过 `ANDROID_HOME` 指定路径。安装了多个 NDK 版本时，通过 `NDK_HOME` 指定本项目使用的版本。Debug APK 会写入 `src-tauri/gen/android/app/build/outputs/apk/`。

### 配置和连接百度网盘

默认使用设备码授权。输入 App Key 和 Secret Key 后，获取设备授权码，再在应用内打开百度授权页，输入显示的设备码。完成授权后使用授权页可拖动的「关闭浏览器」按钮回到 AutoBackup，应用会按百度返回的间隔查询状态。设备码授权不依赖本机回调。若当前百度应用使用目录授权，可勾选「使用本机回调授权」，按下列步骤配置。


1. 在[百度网盘开放平台](https://pan.baidu.com/union)注册开发者并创建应用。确认该应用已有网盘访问权限，在控制台查看 **App Key** 和 **Secret Key**。授权请求使用 App Key 作为 `client_id`，换取令牌时使用 Secret Key 作为 `client_secret`。
2. 在该应用的 **安全设置 → OAuth 授权回调地址** 精确登记固定地址 `http://127.0.0.1:8787/oauth/callback`。这是当前设备的回环地址，按[百度网盘官方 SDK 的 loopback 授权说明](https://github.com/baidu-netdisk/baidu-drive-sdk-go#认证-auth)配置，无需部署回调网站。配置须包含协议、端口和路径。遇到 `redirect_uri_mismatch` 时核对地址及其生效时间。
3. 打开 AutoBackup，只填写 **App Key** 和 **Secret Key**，点击 **打开百度授权**。应用先监听本机 8787 端口，手机随后在应用内打开百度授权页，桌面端使用默认浏览器，请求 `basic,netdisk` 权限。百度密码只在百度官方页面输入。
4. 在同一设备完成授权，关闭授权页并返回 AutoBackup。应用核对回调的随机 `state` 并向百度换取令牌。授权请求有效期为 10 分钟。手机系统暂停本机监听时，可展开「浏览器无法自动回调」，粘贴浏览器地址栏的完整网址。端口被其他应用占用时，关闭占用程序后重试。
5. 界面显示 **百度网盘已授权** 即可确认令牌交换完成。各系统都会在提交时通过本机安全凭据存储保存应用密钥，并在授权成功后保存令牌。重启会恢复连接，有 refresh token 的设备码会话在令牌临近过期时自动续期。目录回调模式或百度未返回 refresh token 时，令牌到期后需重新授权，已保存的密钥可直接沿用。**断开连接**会清除本机密钥和令牌。Windows 使用凭据管理器，macOS 和 iOS 使用钥匙串，Android 使用 Keystore，Linux 需要运行并解锁支持 Secret Service 的钥匙环（例如 GNOME Keyring）。

该流程使用百度网盘目录授权。授权页为 `/union/oauth/authorize`，令牌端点为 `/xpan/oauth/get?method=token`，详见[百度网盘官方 SDK](https://github.com/baidu-netdisk/baidu-drive-sdk-go#认证-auth)。请使用自己的百度网盘应用凭据，自行保管 Secret Key，避免将密钥、授权回调网址和令牌提交到仓库。

### 手机备份权限

启动页的「备份权限」可随时展开，选择「稍后」仍可完成百度账号授权。点「允许访问」会调用系统相册授权；如果系统已禁止再次弹窗，会直接打开 AutoBackup 的系统设置。只允许部分照片或视频时，页面会标明授权范围。点「后台运行 → 打开设置」可进入 AutoBackup 的应用设置检查电池或后台刷新选项，返回应用后会重新读取状态。后台备份何时执行仍由任务队列与操作系统调度决定，目前尚未接入自动备份队列。

### 局域网互传

两台设备连到同一个 IPv4 局域网，在「附近设备与共享」各自填写用户名并开启共享。点击设备，输入对方屏幕上的配对码。配对后，两端都能选择对方发送剪贴板文字、图片和文件。剪贴板采用手动粘贴发送和复制接收。图片与文件沿用浏览器发送和本地传输记录。

「关闭共享」会停止本机发现与广播、结束已配对会话、清除本次收到的剪贴板文字。用户名保留，重开后会生成新的配对码。手动接收链接是另外一个入口，可独立关闭。同一网络屏蔽 Bonjour/mDNS 或启用客户端隔离时，附近设备可能无法出现。传输流量为局域网 HTTP，请在可信网络中使用。

手动链接流程如下。

1. 在接收设备上打开「局域网互传」，点击「开启接收」。如系统提示，允许应用访问局域网。
2. 将链接发给与接收设备处在同一 IPv4 局域网的设备。发送端可通过 AutoBackup 的「发送文件」打开链接，也可以直接用系统浏览器打开，再多选文件发送。单文件上限为 10 GiB。
3. 接收端在「传输记录」中查看文件名、大小和接收时间，并可点「下载」导出。接收记录保存在设备上，发送页显示本次发送结果。接收链接在 15 分钟后或手动停止时失效。

接收期间保持应用打开。此版本使用局域网 HTTP 直传，适合可信网络。访问设备隔离开启时，同一 Wi-Fi 下的设备也可能无法连接。

### GitHub Actions 全平台构建

`AutoBackup CI` 在推送和 Pull Request 时自动执行，也可在 GitHub Actions 手动触发。每个平台独立运行，构建完成后在该次运行的 **Artifacts** 下载产物。

| 平台 | 架构 | 产物 |
| --- | --- | --- |
| Android | ARM64 | Debug APK、Debug AAB |
| iOS | ARM64 | 模拟器 App ZIP、未签名的真机 IPA |
| macOS | Apple Silicon + Intel | Universal DMG |
| Windows | x64 | MSI、NSIS 安装程序 |
| Linux | x64 | DEB、RPM、AppImage |

iOS 真机安装和 TestFlight 需要 Apple 签名及配置描述文件。macOS 与 Windows CI 包未使用发行签名，Android Debug AAB 用于构建验证，应用商店发行需要单独配置签名。

`crates/baidu-netdisk` 提供授权链接、回调地址和 state 校验、授权码换令牌、刷新令牌，以及百度网盘三阶段上传。调用方在后台线程调用阻塞接口，传入稳定且可 seek 的原件，目标目录须提前创建。调用方负责生成随机 state、将其绑定到一次登录、在授权成功后作废，以及安全保存刷新后的令牌。应用公开分发前，需使用百度测试应用实际确认授权、目录、分片大小和续期。当前协议测试使用本地模拟 HTTP 服务。

照片和视频原件使用同一分片协议，不在手机端转码。后台队列接入时调用 `BaiduClient::upload_resumable`，按百度账号和目标路径保存 `UploadCheckpoint`。上传前保存会话，合并前记录最终确认阶段。恢复时传入同一原件和检查点，根据百度返回的缺片列表补传；会话明确过期时申请新会话。合并结果不明确时先查询目标文件并校验路径、长度和 MD5。调用方在原子提交网盘文件 ID 后清除检查点。当前手机端的相册读取、队列持久化及后台调度仍待接入。

### GitHub Releases

每次分支推送或手动运行分支构建，都会在成功后自动发布带运行编号的预览版，无需在提交消息中添加标记。推送与 `src-tauri/tauri.conf.json` 匹配的版本标签（例如 `v0.1.0`）会按标签发布，带后缀的标签发布为预览版。Pull Request 构建用于验证，安装包保存在 Actions 的 Artifacts 中。

五个平台的构建与协议测试全部通过后，流程会验证并上传 APK、AAB、iOS IPA、iOS 模拟器 ZIP、DMG、MSI、EXE、DEB、RPM 和 AppImage，再发布 [GitHub Release](https://github.com/qiphon/autobackup/releases)。Android 包为调试签名，iOS IPA 未签名，桌面包未使用发行签名。各作业仍会上传自己的 Actions 产物。

### 自动备份应用配置

授权前填写百度网盘「我的应用数据」下的应用目录名，例如 `AutoBackup`。目录名应与[百度网盘开放平台登记的产品名称](https://help.baidu.com/question?class=0&id=1002125&prod_id=257)一致。连接成功后，应用会自动把授权方式和已保存的局域网用户名写为 JSON，上传到 `/apps/<应用目录名>/autobackup-config-<唯一编号>.json`。连接期间修改并保存局域网用户名也会触发备份。每份备份使用独立文件名，保留已有版本。

在「百度网盘已连接」页面可查看上传结果、更正目录名或手动重试。备份文件只包含上述设置及格式版本，App Key、Secret Key、访问令牌、配对码和剪贴板内容留在本机。

### Android 文件备份和下载

1. 连接百度网盘并确认应用目录名。在相册权限中授予全部图片或全部视频访问权限，或从系统文件选择器选取一个文件夹。
2. 在首页「文件备份与下载」使用「自定义上传」多选文件并移除不需要的项目，也可以选择图片、视频或文件夹并扫描，确认文件数量后开始上传。文件夹模式递归扫描子文件夹，上传文件平铺在应用目录中，独立文件名可避免同名覆盖。当前上传批次在应用内手动启动。
3. 打开「查看网盘备份」，点击文件旁的「下载」，在 Android 保存对话框中选择保存位置。列表也支持下载配置备份。上传和下载各使用一份本地临时文件，设备需要留出对应空间。

单个文件使用分片上传，临时网络错误时会尝试用同一次上传会话续传。失败文件可在当前批次重试。空文件暂不支持上传，会列在失败清单中。应用退出后会结束批次，后台相册调度与跨进程恢复尚未接入。

### 启动时检查更新

启动后自动查询 GitHub Releases，按 Actions 构建编号比较包含当前平台安装包的已发布版本，包含预览版。点击「下载并升级」后，应用下载并校验文件大小和 SHA-256，再调起系统安装界面。选择「稍后」可跳过本次提示。

Android ARM64 首次安装可能需要允许本应用安装未知来源应用。要让不同构建可以覆盖安装，在 GitHub Actions Secrets 设置 `ANDROID_DEBUG_KEYSTORE_BASE64`，值为固定的 Android 调试 keystore 的 Base64（默认 androiddebugkey 别名及 android 密码）。已安装的 APK 必须使用相同签名。请勿将签名文件提交到仓库。

Windows 使用 EXE，macOS 打开 DMG，Linux 根据系统打开 DEB、RPM 或定位 AppImage。iOS 目前发布未签名 IPA，暂不提供应用内升级。

### 应用内浏览器

点击「局域网互传」旁的「浏览器」直接打开百度首页。轻触浮动的「退出浏览器」返回网址输入和下载列表，拖动可移动按钮。输入网址后点「打开」访问指定网页。未填写协议时使用 HTTPS。网页在应用自己的浏览器窗口或页面中显示。普通 HTTP(S) 文件下载会自动保存，下载列表显示状态和保存位置。

- Windows、macOS、Linux 保存到系统下载目录。
- Android 10 及以上保存到公共 Download 目录，旧版本保存到应用自己的 Download 目录。
- iOS 可通过「文件 → 我的 iPhone／iPad → AutoBackup → Downloads」访问。
- 只有服务器支持 Range 且提供可验证的强 ETag 时，较大的文件才会分四段并行下载。其他文件使用单连接下载。
- 下载不覆盖已有同名文件。普通 GET 文件链接受支持，网页脚本生成的 blob 文件和必须由表单提交生成的下载暂不支持。

## 1. 产品目标与首版范围

用 Tauri 2 开发 Android 和 iOS 应用，将用户授权范围内、所选相册的照片和视频原件单向备份到个人百度网盘。首次备份由用户启动，后续增量备份由系统调度。支持仅 Wi-Fi、暂停、继续、立即备份、失败重试、按账号查看状态，以及退出登录。

默认写入百度开放平台分配的应用目录。保留媒体原件及原件自带元数据；本地删除或取消选择相册只影响后续任务，网盘副本保留。首版范围排除双向同步、网盘还原、跨设备内容去重、桌面端和其他网盘。Live Photo 等多资源资产先验证，完整保留能力确认后再纳入支持范围。

默认按个人内测设计，Android 签名 APK 优先交付，iOS 提供 TestFlight 验证。发布版的最低系统版本、视频大小上限和后台能力说明，以接口实测、真机覆盖与发行要求确定。

## 2. 原计划中的架构与职责

| 模块 | 职责 |
| --- | --- |
| Tauri 2 + Vue 3 + TypeScript | 登录引导、相册选择、备份设置、任务进度、错误处理操作；桥接调用只传配置、标识和状态 |
| Rust 核心 | 定义上传状态机、路径规则、重试分类、分片计划、百度协议解析及 SQLite 迁移；同步入口可由原生宿主调用 |
| Android Kotlin | MediaStore 授权和分页读取、WorkManager 调度、系统网络限制、读取原件和安全凭据 |
| iOS Swift | PhotoKit 权限和原件导出、BGTaskScheduler、后台 URLSession 与原生回调恢复；验证 PhotoKit 后台上传扩展 |
| 可选授权服务 | 百度流程确实要求保密凭据时，由服务完成必要的授权码交换和续期；媒体文件始终由手机直传百度 |

后台入口独立于 WebView。若原生后台宿主在验证中无法稳定装载共享 Rust 库，原生负责系统调度与传输，共用数据库契约和协议测试样例。原生优先流式读取或按分片写入临时文件，避免把完整视频装入内存。iOS 使用系统接管的文件上传时保留临时文件直至回调落库，并在恢复后清理孤立文件。

## 3. 百度网盘接入

1. 注册独立的百度开放平台应用。用测试账号确认开发模式、授权范围、可用目录、登录方式、回调限制、令牌刷新、限流和账号对应的文件/分片上限。
2. 通过系统浏览器使用百度官方授权。验证授权码模式和设备码模式的实际可用性，按测试结果决定能否无服务部署。回调校验 state，百度明确支持时使用 PKCE。涉及产品级 client_secret 的流程由授权服务处理。凭据进入 iOS Keychain 或 Android Keystore 支持的加密存储。
3. 用 `precreate → superfile2 → create` 完成上传。记录 uploadid、每片结果和目标路径，处理服务端已存在分片、上传会话过期、令牌过期和重试退避。最终创建成功且响应匹配目标文件后，写入网盘文件 ID。
4. 创建请求超时且结果未知时，先按确定路径查询并核对可用的文件元数据，再决定是否重试。使用稳定文件名、明确的冲突策略和账号隔离，避免重复副本和覆盖用户已有文件。认证失效、空间不足、文件超限分别给出可执行提示。

## 4. 队列与后台行为

- SQLite 持久化账号、相册选择、媒体源标识与版本、目标路径、分片、重试次数和下次执行时间。媒体入队与扫描游标推进使用同一事务；权限变化、扫描重建和编辑需要重新比对，防止漏档。
- 状态为待处理、上传中、重试等待、需要用户处理、已备份。事务认领任务并使用可过期租约，协调手动备份和后台任务。账号切换、暂停或取消授权时中断或停止后续调度，回调按账号与任务代次隔离。
- 对稳定源标识和资源版本做幂等入队。相册切换、同名照片及编辑后重新备份按确定的路径规则处理。对错误进行分类，区分可自动重试、需要重新登录、空间不足和本地原件不可用。
- Android 使用唯一 WorkManager 任务和周期补扫。权限有限时只处理可见媒体，并显示覆盖范围。实测重启、系统省电、进程被回收和代表性厂商 ROM。
- iOS 使用系统调度的后台任务发现和准备资源，交由后台 URLSession 传输已准备的文件请求。验证锁屏后分片回调、进程重启后恢复和最终合并。iOS 26.1+ 用真机验证 PhotoKit 后台上传扩展与百度多步骤协议能否配合；若不可用，采用系统调度扫描、已排队后台传输和打开应用时补扫的方案，并在界面明确当前能力。
- 支持展示仅 Wi-Fi 等待、最近扫描、最近成功上传及失败原因。日志脱敏，排除令牌、照片内容、原始 URI 和含凭据的请求 URL。

## 5. 里程碑与验收

| 阶段 | 交付 | 通过条件 |
| --- | --- | --- |
| M0 技术验证 | 百度授权与分片验证、Android/iOS 原生实验、记录实际设备与系统版本 | 测试账号登录和续期成功，图片和多分片视频能在百度客户端打开；测出 iOS 锁屏后能否发现新图、续传并完成合并，形成发行能力决策 |
| M1 应用与核心 | Tauri 工程、移动端桥接、队列迁移、模拟百度服务、基本界面 | CI 通过，暂停/恢复与错误状态可观察，模拟端到端和队列恢复符合预期 |
| M2 Android 内测 | 相册筛选、手动及后台备份、网络限制、签名 APK | 代表性真机通过增量、断网、重启、锁屏与权限变更测试，重复执行无额外网盘副本 |
| M3 iOS 内测 | PhotoKit 接入、系统后台上传、签名及 TestFlight | 真机通过已排队传输与恢复验证；新媒体发现能力和时间边界记录在验收结果及产品说明 |
| M4 发布准备 | Android AAB 与 iOS 发行构建、隐私文案、许可申报、签名和构建产物归档 | 内测无 P0 缺陷；目标分发渠道完成权限申报、签名与安装验证；以实测功能填写商店说明 |

M0 优先验证两端差异，可与 M1 骨架并行。Android 交付独立于 iOS 扩展结果；iOS 的发布说明以真机记录为准。账号、真机和签名材料到位后再确认交付日期。

## 6. 测试与发布

- 每项核心行为先写验收用例及可自动化的回归测试，再实现。单元测试覆盖路径、状态机、分片边界、重试和账号隔离。模拟百度 API 覆盖刷新竞争、超时、限流、丢失最终响应、部分分片成功、空间不足与重复提交。
- 真机验收覆盖首次全量、后台增量、仅 Wi-Fi、锁屏、系统回收、用户强退后重开、权限收窄或撤回、照片编辑、同名文件、长视频、iCloud 仅云端原件、切换账号。记录系统版本、后台触发条件、完成耗时和网盘结果。用专用百度测试账号与测试相册。
- GitHub Actions 分开运行前端检查、Rust 格式/静态检查/测试、Android 构建及 macOS 上的 iOS 构建。内测和正式产物分别签名，签名材料置于受限的 Actions secrets；产物带版本和提交 SHA。百度真机联调使用独立凭据，避免每次 CI 都写入真实网盘。
- 正式发布前核实 Apple 签名与分发配置、Google Play 照片与视频权限申报、隐私披露、诊断导出脱敏及签名升级安装。用旧版数据库做升级演练，验证已有任务可恢复。

## 7. 首个开发批次

1. `chore/bootstrap`：初始化 Tauri 2 + Vue 3 + TypeScript、Rust 工作区、Android/iOS 工程和最小 CI。
2. `spike/baidu-upload`：固定测试样本，验证授权、续期、目录、分片和重复提交；写入接口契约测试。
3. `spike/mobile-background`：Android 验证 WorkManager + MediaStore；iOS 在物理设备验证发现、导出、系统传输与合并。记录可复现步骤。
4. M0 复盘：确定无服务或授权服务方案、最低支持版本、首版最大视频大小和 iOS 功能描述，再按 M1 至 M4 交付。

## 参考资料

- [Tauri 移动端插件开发](https://v2.tauri.app/develop/plugins/develop-mobile/)
- [Tauri 开发环境](https://v2.tauri.app/start/prerequisites/)
- [Android WorkManager 调度](https://developer.android.com/develop/background-work/background-tasks/persistent/getting-started/define-work)
- [Google Play 照片与视频权限](https://support.google.com/googleplay/android-developer/answer/16558241)
- [Apple PhotoKit 后台资源上传](https://developer.apple.com/documentation/photokit/uploading-asset-resources-in-the-background)
- [Apple 后台 URLSession](https://developer.apple.com/documentation/foundation/downloading-files-in-the-background)
- [百度网盘开放平台上传说明](https://help.baidu.com/question?class=0&id=1002126&prod_id=257)
- [百度网盘应用目录说明](https://help.baidu.com/question?class=0&id=1002125&prod_id=257)
- [百度网盘设备码授权说明](https://help.baidu.com/question?class=0&id=1002107&prod_id=257)
