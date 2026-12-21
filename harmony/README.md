# AutoBackup 鸿蒙开发版

同步 feat/multi-cloud-storage 的 0685f0b6，共用根目录 Vue 页面、测试及 .agents/skills。DevEco Studio 打开 harmony，最低 API 12。本地页面使用原生桥，独立 ArkWeb 打开外部链接及授权页，不注入原生桥。应用标识 com.qiphon.autobackup。

## 构建

在仓库根目录用 Node 24 执行以下命令。每次修改 Vue 页面后重新生成资源。

```sh
npm ci
npm test
HARMONY_BUILD=1 npm run build -- --base ./
node harmony/bundle.mjs
cd harmony
ohpm install --all
hvigorw assembleHap --mode module -p product=default -p module=entry@default -p buildMode=release --no-daemon
```

AutoBackup CI 的 harmonyos 作业会检查 HAP 中的离线页面并上传 HAP 和 SHA256SUMS。默认未签名。真机调试可在 DevEco Studio 的 Project Structure → Signing Configs 配置自己的证书和设备 Profile，在本地签名，勿提交签名材料或含密码的构建配置。

## 测试与设备验收

tests/features.test.js 覆盖共享页面，tests/harmony.test.js 使用模拟的原生服务验证命令。下表为待执行的设备验收用例。

|场景|操作与预期|
|---|---|
|启动与导航|飞行模式冷启动，能看到本地首页。窄屏、暗色、键盘焦点正常。系统返回依次退出预览、目录、设置，再确认退出。|
|授权|输入百度应用密钥，复制验证码后打开内置浏览器授权，回到应用连接。重启恢复，断开后重启不再连接。过期后重新授权。|
|手动备份|选择文档、照片、视频、单层文件夹，取消应保留原选择。上传跨 4 MiB 的文件，断网失败后重试，下载比对 SHA-256。再次上传跳过同名文件。单文件上限 4 GiB，不支持空文件。|
|网盘|打开超过 100 项的目录并翻页，预览图片、MP3 和 MP4，检查拖动、暂停和返回。取消保存不显示成功。播放依赖百度直链和系统解码能力。|
|书签与设置|增删、分类、编辑首页、书签和设备名，备份到应用目录后重新导入。非法网址拒绝导入。|
|本地配置|导出带密码的鸿蒙配置，错误密码或取消确认不能覆盖配置。文件及最近五条历史均可恢复。该格式暂不兼容原生 Android 配置文件。|
|局域网|用其他设备生成接收链接，鸿蒙端打开发送页选择文件，接收设备核对文件。公网链接应拒绝。|
|未适配|多云目标、并发视频缓存、后台增量备份、自动刷新令牌、局域网接收与发现、剪贴板、投屏、内置浏览器下载管理和应用内升级仍需鸿蒙原生实现及真机验证。|

[华为开发者文档](https://developer.huawei.com/consumer/cn/doc/doccenter) · [命令行构建](https://developer.huawei.com/consumer/cn/doc/harmonyos-guides/ide-hvigor-commandline)
