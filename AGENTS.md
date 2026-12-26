# AutoBackup 仓库协作

## 完成任务与构建检查

每次完成代码、测试、文档或项目配置改动后，按 [自动推送与构建检查](.agents/skills/autobackup-ci-check/SKILL.md) 验证、提交并自动推送到 `qiphon/autobackup` 的目标分支。每次成功更新远端分支（含自动修复）后，在推送完成 10 分钟后检查一次该提交的 GitHub Actions。执行已调度的检查时直接进入「到点检查一次」。用户明确要求仅本地处理时按用户要求执行。

## 界面开发

所有页面、组件和样式修改先阅读 [shadcn-ui](.agents/skills/shadcn-ui/SKILL.md)。项目使用 Vue 3，沿用现有原生控件与 Lucide 图标，在 src/theme.css 中维护语义颜色、控件和焦点样式。页面布局写在各 Vue 文件中。检查浅色、暗色、手机窄屏与键盘操作。

技能来自 [google-labs-code/stitch-skills](https://github.com/google-labs-code/stitch-skills/tree/953d8f86cb1d19517afc93350e376b56778ee73e/plugins/stitch-build/skills/shadcn-ui)，按 Apache-2.0 分发。目录中的 React 示例仅作参考。
