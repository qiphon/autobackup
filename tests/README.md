# AutoBackup 回归测试

在仓库根目录运行 `npm ci` 和 `npm test`。界面测试挂载实际 Vue 组件，用模拟 Tauri 命令返回授权、权限、文件、下载、互传和更新状态。运行 `python3 -m unittest discover -s tests` 验证安装包归档。

运行 `cargo test --locked --manifest-path crates/baidu-netdisk/Cargo.toml` 与 `cargo test --locked --manifest-path crates/lan-transfer/Cargo.toml` 验证网盘协议和本地网络。安装 Tauri 构建依赖后执行 `npm run build` 和 `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib` 验证应用层。

使用 Kotlin 和 JDK 验证 Android 扫码网址校验规则。

```sh
src=crates/mobile-permissions/android/src/main/java/com/qiphon/autobackup/permissions
kotlinc "$src/BrowserQr.kt" tests/BrowserQrTest.kt -include-runtime -d /tmp/qr.jar && java -jar /tmp/qr.jar
```

## 百度网盘视频

用同一段 H.264 视频分别测试索引在开头和末尾的 MP4，再用 MKV 检查内置播放器。固定带宽和请求延迟，每次关闭预览后重新打开，分别记录获取播放链接和从打开流到首帧显示的耗时。连续测试三次取中位数。播放后向前、向后拖动进度，确认画面继续更新，关闭预览后下载停止。

`crates/baidu-netdisk/src/download/playback.rs` 中的测试覆盖首段停滞、尾部索引、跨段跳转和缓存失败回退。`tests/drive-video-range.test.js` 验证内置播放器的预读和文件末尾边界。升级 liberika 时检查 `scripts/drive-player.mjs`，构建后可在 `dist/licenses/liberika/source.js` 查看调整后的读取逻辑。

## Windows 安装完成页

在装有 NSIS 3 的 Windows x64 上，从仓库根目录运行以下 PowerShell 命令。测试点击安装页的「完成」，检查普通启动与快捷方式回调，并用测试程序的副本接收管理员启动参数，不会触发真实授权。

```powershell
$testExe = Join-Path $env:TEMP "AutoBackup-launch-options.exe"
makensis "/DOUTPUT=$testExe" tests\windows-installer.nsi
if ($LASTEXITCODE) { throw "无法编译安装页测试" }
foreach ($case in "normal", "switch", "none", "admin", "admin-only", "admin-from-off", "nothing") {
  $result = Start-Process -FilePath $testExe -ArgumentList $case -Wait -PassThru
  if ($result.ExitCode) { throw "安装页测试 $case 失败，退出码 $($result.ExitCode)" }
}
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib windows_admin::tests
```

Windows CI 使用与安装包相同的 x86 Unicode 模板，检查三种启动方式互斥、切换选择和独立创建桌面快捷方式。测试副本只接受一次 `--setup-admin` 启动。已具备管理员权限的 Windows 构建机还会单独运行新编译的应用，验证启动程序在确认子进程已提权后退出，且只留下一个带 `--require-admin` 的应用进程。

在启用 UAC 的 Windows 上进行以下手工验证。

1. 从普通权限的旧版应用发起升级。分别用 Release、Actions 通道，覆盖原安装目录后再测试安装到另一个目录。安装程序启动后旧进程应退出。安装程序无法启动时，旧应用应保留并可重试。
2. 选择「以管理员身份运行 AutoBackup」，确认其余两个选项未选中。点击「完成」并同意系统授权，确认安装器不会等待应用退出。应只打开一个窗口，设置中的「Windows 管理员权限」和任务管理器中该进程的「已提升」列都应显示已提权。
3. 重新安装并选择管理员运行，取消 UAC。应提示启动未完成，不打开普通权限窗口。桌面快捷方式仍按普通权限启动。

## Windows 管理员程序与跨屏

1. 允许另一台电脑控制 Windows 键鼠并开启双向剪贴板。让 Windows 弹出 UAC 提示，停留至少 5 秒。在本机确认或取消，切回普通窗口，检查键鼠和剪贴板能继续使用，受阻期间的点击和按键没有补发。拖动中切换时确认没有卡住的鼠标按键。
2. 在 Windows 上以管理员身份运行 AutoBackup。再次授权后，确认能操作已提升的普通应用窗口，系统安全桌面仍需在本机操作。
3. Windows 作为控制端时打开管理员程序，确认会回到跨屏待命。移回屏幕内后再次跨屏，检查没有残留输入。按 Esc 或撤销授权后不应自行恢复。

## Android 单元测试

Tauri 首次生成 Android 的 Gradle 设置后，在 `src-tauri/gen/android` 中运行以下命令。首次运行需要联网，Gradle 会缓存测试依赖并校验 Robolectric 使用的 Android 14 SDK。第二条命令清理插件构建目录后离线复跑，覆盖传输服务、键鼠控制和更新包校验。

```sh
bash gradlew :tauri-plugin-autobackup-permissions:testDebugUnitTest
bash gradlew --offline :tauri-plugin-autobackup-permissions:clean :tauri-plugin-autobackup-permissions:testDebugUnitTest
```

升级 Robolectric 或调整 `TransferTest` 的 API 级别时，请同步核对 `crates/mobile-permissions/android/build.gradle.kts` 中的 `android-all-instrumented` 版本和 Maven Central 发布的 SHA-512。

## 键鼠回归

行为参考 [TwinDesk f8eb782](https://github.com/InukaAsith/TwinDesk/tree/f8eb78214ff691fc3c5306b96bd1f0857992d2ca)。先运行上面的前端、局域网、应用层和 Android 单元测试。

| 参考行为 | 自动测试 |
| --- | --- |
| 触控板、软键盘、空中鼠标、输入法提交与快速切换 | `tests/input.test.js` |
| 四边穿屏与返回、按住修饰键穿屏、Scroll Lock/F14、Esc | `tests/input-edge.test.js`、`src-tauri/src/input_edge.rs` |
| `inputlane-kvm` 的移动与点击顺序、拒绝重放、切换授权 | `crates/lan-transfer/src/socket_tests.rs` 和 `sharing/input/tests.rs`，Linux 上用不同回环地址配对 |
| `remote-input` 的按下与抬起映射、修饰键修复、中断复位、接收权限 | `src-tauri/src/input_desktop/tests.rs` 和 `src-tauri/src/input/tests.rs` |
| [TwinDesk b1f905b](https://github.com/InukaAsith/TwinDesk/tree/b1f905b6740b1c96bfa52ef799d3fd6c4e39cd9b) 的 Mac 滑动结束动作、系统版本方向、Windows 快捷键，以及多指触点、取消、去重与队列积压 | `src-tauri/src/pointer.rs` 和 `pointer/{mac_contacts,mac_swipe,quartz,stream,windows_swipe}.rs`，Quartz 事件用例需在 macOS 上执行 |
| 接收端手势授权、旧授权与按设备恢复、手势权限提示 | `tests/windows-sharing.test.js`、`tests/mouse-crossing.test.js` 和 `crates/lan-transfer/src/socket_tests.rs` |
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
| Android 备份 | 多选后移除、取消选择、全图片、全视频、含子目录和同名文件的文件夹 | 上传确认数量正确，按保存后的文件名跳过重复项，空文件列入失败清单 |
| Android 锁屏备份 | 手动备份多个大文件并锁屏，分别允许和拒绝通知权限，使用通知或应用内按钮中止 | 锁屏后可继续到下一文件，授权时通知显示进度和速度，停止后释放唤醒锁 |
| Android 自动恢复 | 选取超过 32 个新文件，上传时模拟系统回收进程，等待重新调度，再停止单次任务 | 继续待处理队列，主百度账号仅补传缺片，已完成文件不重复，后续定时检查保留 |
| Android 锁屏互传 | 在配对连接和网页会话分别收发多份文件，锁屏后在对端比对内容，另测与手动备份并行 | 传输不依赖页面定时器，分别停止互不影响，所有任务结束后通知消失 |
| Android 后台诊断 | 自动备份时断开 Wi-Fi，或在系统设置中强制停止后重新打开应用 | 在备份权限中查看中断记录，Android 11 及以上可显示系统报告的进程退出原因 |
| 分片 | 上传 4 MiB 边界上下各一字节及大视频，中途断网再恢复 | 失败有提示，当前会话重试后下载内容 SHA-256 一致 |
| 恢复 | 翻页下载文件及 JSON，取消一次，再选本机位置保存 | 取消无成功提示，保存的内容和名称匹配 |
| 互传 | 两台设备同网发现，修改昵称，错误配对码再正确配对，交换图片、文件和文字 | 错码拒绝，正确设备收取，关闭共享后停止发现 |
| 设备连接 | 电脑出示二维码，手机取消扫码后再扫码确认，另一台设备在屏蔽组播的网络手动输入地址和配对码 | 取消时不发起连接，旧码使用后失效，两台设备均可传输 |
| 触控板滚动 | 双方升级后在 Mac 授予辅助功能权限。分别在主窗口前台和最小化时跨屏，双指慢滚、横滚、快速滚动后立刻点击 | 只有被控端滚动，Mac 接收端能响应小于一行的位移。点击位置正确，连续操作无需重新授权 |
| Mac 系统手势 | 在被控 Mac 打开支持捏合的应用并创建两个桌面。从另一台 Mac 捏合、左右切换桌面、上滑进入调度中心，再做一次中途撤销的滑动 | 缩放和桌面切换发生在被控端，控制端不切换桌面，取消时不切换。按 Esc、回屏或切换设备后本机手势恢复 |
| Mac 后台控制 Windows | 在 Mac 开启跨屏，分别切换到另一应用、最小化主窗口超过 5 分钟。连续移动、急停、改变方向、按住左键拖动，再移回本机。重复跨屏后按 Esc 或断开连接 | 移动平滑，指针不会反向跳动或提前回屏。拖动不丢失，退出后本机光标立即可用，Windows 无残留按键 |
| Mac 控制 Windows | Windows 创建两个虚拟桌面并允许键盘和鼠标。在 Mac 分别使用「开启跨屏」和「桌面穿屏」，按系统配置用三指或四指左右、上下滑，测试取消、失焦、回屏和 Esc | 每次完整滑动仅在 Windows 切换一次虚拟桌面、打开任务视图或显示桌面，Mac 不切换空间。取消不执行，失焦或退出后手势只在 Mac 生效 |
| 仅鼠标和手势 | Windows 只勾选「允许三指和四指手势」后允许鼠标。Mac 选仅鼠标，分别用三指、四指上下滑和左右滑，快速收回手指取消，尝试输入文字和双指滚动。断开后重新连接 | Mac 先识别方向，收到对端回复后显示「对方已收到手势数据」。连续两次同向滑动分别确认。Windows 每次只执行一个桌面动作，取消、双指滚动和捏合均不切桌面，不接收文字。已记住的同一配对恢复授权，其他设备不获得该权限 |
| Windows 共享中的手势授权 | 恢复旧的仅鼠标授权，Mac 只开启鼠标，三指上滑。在 Windows 点「管理跨屏手势」，开启手势再滑动，关闭后重试。再允许对方控制键盘，Mac 保持原连接 | 未授权时只提示已收到手势，切到网盘后共享状态栏也提示未授权。开启后 Win + Tab 触发一次，关闭后停止，不补发旧手势，不断开鼠标。Windows 允许键鼠后即使 Mac 只发鼠标也能切换桌面 |
| Windows 桌面穿屏 | 「本机授权」分别选择「仅鼠标」「鼠标和三指、四指手势」「键盘和鼠标」。Mac 使用「桌面穿屏」，测试双指滚动、上滑、文字输入 | 三种权限均可滚动。后两种可以切换桌面，仅最后一种允许打字 |
| Mac 手势权限 | 在 Mac 撤销辅助功能或输入监控，打开控制面板，再按提示授权、重启并重新跨屏 | 进入面板不会主动申请权限，按按钮才打开相应设置。授权后提示消失，缺失权限不阻塞普通鼠标 |
| 跨平台手势 | 两端勾选「键盘跟随鼠标跨屏」，从 Mac 对 Windows 执行捏合和切换桌面。仅允许鼠标且不勾选手势后重测 | 开启键盘共享时缩放与虚拟桌面快捷键生效。仅鼠标时不发送快捷键，普通移动和滚动仍可用 |
| Mac 三指、四指 | 分别在系统设置选三指或四指切换空间，测试 macOS 27 与早期版本互控、Mac 控制 Windows，开启键盘跟随 | 左右切换对端桌面，上滑调度中心或任务视图，下滑应用窗口或显示桌面。中途撤销、滑回原位及回屏后无额外动作 |
| Windows 精准触控板 | 控制 Windows 和 Mac，分别测试三指左右滑、四指左右滑、三指和四指上下滑、双指滚动、依次抬指、Esc 和失焦 | 三指横滑切应用，四指横滑切桌面，上滑总览，下滑显示桌面。一次滑动只执行一次，双指正常滚动，退出后不再转发。若系统先切换本地应用，禁用本机相应滑动后重测 |
| 相册与文件夹共享 | 三台设备中仅向一台开启手机相册和多层目录，新拍照片和视频并进入子目录，覆盖安装后自动重连 | 授权端可浏览、播放、拖动进度和保存，重连恢复权限，另一台设备与网页不可见，关闭后旧编号失效 |
| 桌面输入恢复 | 两端自动配对后开启跨屏、键盘跟随和双向剪贴板，重启或覆盖安装，更换连接端口 | 不需要额外勾选即可恢复，临时配对不恢复，取消自动恢复后不再恢复，停止键鼠控制可保留已记住的剪贴板授权 |
| 双端升级后恢复剪贴板 | Mac 和 Windows 自动配对并都开启剪贴板。停止鼠标共享，依次覆盖安装。两端错开启动，断开期间复制一段测试文字，重连后分别在两端复制不同的新文字。取消一端的剪贴板同步，再重启双方 | 两端开关保持勾选，不恢复鼠标，不补发旧文字，新文字能双向同步。取消后仅该端保持关闭，另一端不替它开启 |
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
