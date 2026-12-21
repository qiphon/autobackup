# AutoBackup 仓库协作

每次成功推送分支到 `qiphon/autobackup` 后，包括自动修复推送，执行 [推送后构建检查](.agents/skills/autobackup-ci-check/SKILL.md) 中的调度步骤。为该次推送安排 15 分钟后的一次检查，确认调度成功后结束当前工作，不等待 Actions 完成。执行已调度的检查时直接进入检查步骤。

## 界面开发

所有页面、组件和样式修改先阅读 [shadcn-ui](.agents/skills/shadcn-ui/SKILL.md)。项目使用 Vue 3，沿用现有原生控件与 Lucide 图标，在 src/theme.css 中维护语义颜色、控件和焦点样式。页面布局写在各 Vue 文件中。检查浅色、暗色、手机窄屏与键盘操作。

技能来自 [google-labs-code/stitch-skills](https://github.com/google-labs-code/stitch-skills/tree/953d8f86cb1d19517afc93350e376b56778ee73e/plugins/stitch-build/skills/shadcn-ui)，按 Apache-2.0 分发。目录中的 React 示例仅作参考。

## 设备验证码授权

所有涉及百度网盘、OneDrive 或类似验证码授权的入口，先阅读并遵循 [设备验证码授权交互规范](.agents/skills/autobackup-device-auth/SKILL.md)：先提示复制验证码，再打开应用内浏览器，授权后返回原页面并继续原有授权流程。
