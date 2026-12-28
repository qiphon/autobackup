# AutoBackup 回归测试

在仓库根目录运行 `npm ci` 和 `npm test`。界面测试挂载实际 Vue 组件，用模拟 Tauri 命令返回授权、权限、文件、下载、互传和更新状态。运行 `python3 -m unittest discover -s tests` 验证安装包归档。

运行 `cargo test --locked --manifest-path crates/baidu-netdisk/Cargo.toml` 与 `cargo test --locked --manifest-path crates/lan-transfer/Cargo.toml` 验证网盘协议和本地网络。安装 Tauri 构建依赖后执行 `npm run build` 和 `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib` 验证应用层。

使用 Kotlin 和 JDK 验证 Android 扫码网址校验规则。

```sh
src=crates/mobile-permissions/android/src/main/java/com/qiphon/autobackup/permissions
kotlinc "$src/BrowserQr.kt" tests/BrowserQrTest.kt -include-runtime -d /tmp/qr.jar && java -jar /tmp/qr.jar
```

## Windows 安装完成页

在装有 NSIS 3 的 Windows x64 上，从仓库根目录运行以下 PowerShell 命令。测试直接点击完成页控件，验证默认普通启动、切换管理员启动、取消启动和独立创建快捷方式。测试在启动应用前退出，不会触发权限提示。

```powershell
$testExe = Join-Path $env:TEMP "AutoBackup-launch-options.exe"
makensis "/DOUTPUT=$testExe" tests\windows-installer.nsi
if ($LASTEXITCODE) { throw "无法编译安装页测试" }
$result = Start-Process -FilePath $testExe -Wait -PassThru
if ($result.ExitCode) { throw "安装页测试失败，退出码 $($result.ExitCode)" }
```

真机使用 Windows EXE 安装包，分别同意和取消管理员授权。同意时仅启动一个管理员实例，取消时保留安装并提示启动未成功。再次从桌面快捷方式启动应使用普通权限。

## 键鼠回归

行为参考 [TwinDesk f8eb782](https://github.com/InukaAsith/TwinDesk/tree/f8eb78214ff691fc3c5306b96bd1f0857992d2ca)。先运行上面的前端、局域网和应用层测试。Tauri 首次生成 Android 的 Gradle 设置后，在 `src-tauri/gen/android` 中运行 `bash gradlew :tauri-plugin-autobackup-permissions:testDebugUnitTest`。

| 参考行为 | 自动测试 |
| --- | --- |
| 触控板、软键盘、空中鼠标、输入法提交与快速切换 | `tests/input.test.js` |
| 四边穿屏与返回、按住修饰键穿屏、Scroll Lock/F14、Esc | `tests/input-edge.test.js`、`src-tauri/src/input_edge.rs` |
| `inputlane-kvm` 的移动与点击顺序、拒绝重放、切换授权 | `crates/lan-transfer/src/socket_tests.rs` 和 `sharing/input/tests.rs`，Linux 上用不同回环地址配对 |
| `remote-input` 的按下与抬起映射、修饰键修复、中断复位、接收权限 | `src-tauri/src/input_desktop/tests.rs` 和 `src-tauri/src/input/tests.rs` |
| Android 指针、拖拽及滚轮手势、编辑选区、授权超时 | `RemoteInputTest.kt` |

## 真机验收

每次记录系统、设备、提交、实际结果和失败步骤。使用独立测试账号与临时文件。

| 范围 | 操作 | 预期 |
|---|---|---|
| 首页 | 小屏、横屏切换三个标签，授权后返回 | 浏览器可见，文件备份入口在配置备份之前 |
| 授权 | 使用新密钥和旧版已保存密钥分别发起设备码授权，拖动关闭按钮至四角再点击 | 拖动不关闭，点击返回应用，首页显示已连接 |
| 授权异常 | 拒绝、取消、超时后重试，尝试使用上次的设备码 | 旧回调无效，新会话能完成 |
| 凭据 | 五平台重启，断网后再联网，最后主动断开并重启 | 有效会话恢复，临时网络错误保留凭据，断开后清除 |
| 续期 | 临近过期时同时打开列表并上传，再重启 | 有效刷新令牌只轮换一次，失效时提示重新授权 |
| 配置 | 更改局域网用户名并检查网盘 JSON | 生成新版本，文件中无密钥、令牌、剪贴板和配对码 |
| 权限 | 首次拒绝、部分授权、完整授权、系统设置返回 | 显示真实权限，后台设置可打开，拒绝后仍能操作其他功能 |
| Android 备份 | 多选后移除、取消选择、全图片、全视频、含子目录和同名文件的文件夹 | 上传确认数量正确，同名文件独立保存，空文件列入失败清单 |
| 分片 | 上传 4 MiB 边界上下各一字节及大视频，中途断网再恢复 | 失败有提示，当前会话重试后下载内容 SHA-256 一致 |
| 恢复 | 翻页下载文件及 JSON，取消一次，再选本机位置保存 | 取消无成功提示，保存的内容和名称匹配 |
| 互传 | 两台设备同网发现，修改昵称，错误配对码再正确配对，交换图片、文件和文字 | 错码拒绝，正确设备收取，关闭共享后停止发现 |
| 设备连接 | 电脑出示二维码，手机取消扫码后再扫码确认，另一台设备在屏蔽组播的网络手动输入地址和配对码 | 取消时不发起连接，旧码使用后失效，两台设备均可传输 |
| 触控板滚动 | 双方升级后在 Mac 授予辅助功能权限。分别在主窗口前台和最小化时跨屏，双指慢滚、横滚、快速滚动后立刻点击 | 只有被控端滚动，Mac 接收端能响应小于一行的位移。点击位置正确，连续操作无需重新授权 |
| Mac 系统手势 | 在被控 Mac 打开支持捏合的应用并创建两个桌面。从另一台 Mac 捏合、左右切换桌面、上滑进入调度中心，再做一次中途撤销的滑动 | 缩放和桌面切换发生在被控端，控制端不切换桌面，取消时不切换。按 Esc、回屏或切换设备后本机手势恢复 |
| 跨平台手势 | 两端勾选「键盘跟随鼠标跨屏」，从 Mac 对 Windows 执行捏合和切换桌面。仅允许鼠标后重测 | 开启键盘共享时缩放与虚拟桌面快捷键生效。仅鼠标时不发送快捷键，普通移动和滚动仍可用 |
| 断开与恢复 | 同一地址短暂断网再恢复，单独断开一台设备，访问其原发送页 | 网络恢复后可继续共享，被撤销的链接失效，另一设备仍可用 |
| 键鼠 | 先不授权，再仅允许键盘，最后授权两者。按住 Shift 或拖拽时断网 | 未授权时无输入，仅键盘时鼠标无效，断网后不粘键，重连需重新授权 |
| 穿屏 | 两台电脑从左、右、上、下边缘分别穿屏，在对方文档中输入并返回 | 切入位置比例正确，退出后按键只留在本机，Esc 和失焦可结束控制 |
| Android 键鼠 | 手动启用无障碍服务并授权，在普通编辑器测试粘贴、中文、退格、拖拽和停止 | 操作只作用于已授权的设备，点击悬浮停止按钮或锁屏后不再响应 |
| 接收记录 | 链接接收同名文件，重启后逐条下载，停用旧链接 | 独立记录可恢复，旧地址不能继续接收 |
| 浏览器 | 打开网页并后退、刷新、关闭，下载同名文件和不支持分段的文件 | 系统下载目录可找到完整文件，历史记录匹配，无覆盖 |
| 央视频声音 | 在应用浏览器打开 `https://www.yangshipin.cn/tv/home`，播放、手动静音、暂停再播放、更换频道，再访问其他网站 | 仅央视频在新视频源开始时尝试开声，同一视频源保留手动静音，系统音量不变 |
| 视频全屏 | 依次打开无视频页、动态插入视频的页面和多个视频的页面，分别用「•••」和网页播放器全屏 | 仅有视频时显示「视频全屏」，优先放大播放中的画面，退出后保留进度和原布局 |
| 电视遥控器 | 用四向键操作主界面、网页、输入框和菜单，按菜单键或向右选中「•••」后确认，全屏时按返回 | 显示焦点边框，确认只触发一次，可编辑文字，首次返回只退全屏，仍停留在原网页 |
| 浏览器扫码 | Android 和 iOS 轻触「••• → 扫一扫」，依次拒绝相机、取消、扫描文本、扫描带查询参数的 HTTPS 地址 | 前三次不跳转，最后只打开一次，返回可回到原页面，退出扫码后相机关闭 |
| Android 特殊权限 | 分别点后台运行、显示指针、电脑端壁纸，拒绝、授权、撤销并返回 | 状态随授权变化，Android 11 以下没有壁纸入口，拒绝不影响其他权限 |
| 更新 | 对旧版本依次选择稍后、确认、拒绝安装权限、授权安装 | 稍后不下载，授权后打开安装器，升级后不重复提示 |
| 升级通道 | 在 Android ARM64、Windows x64 和 macOS 上从 Release 切到 Actions，重启后下载，再切回 Release | 立即按显示的分支检查并记住选择，下载中不可切换，校验后分别打开对应 APK、EXE 和 DMG，切回后清除旧构建提示 |
| 安装校验 | 测试下载中断、摘要错误、Android 不同签名包 | 提示失败，原应用及用户数据可用 |
| 发布 | 检查五平台安装包、当前提交和预览标签 | 可从 Release 下载对应产物，Android 同签名升级保留设置 |
