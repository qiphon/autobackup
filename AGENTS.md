# AutoBackup 仓库协作

每次成功推送分支到 `qiphon/autobackup` 后，包括自动修复推送，执行 [推送后构建检查](.agents/skills/autobackup-ci-check/SKILL.md) 中的调度步骤。为该次推送安排 15 分钟后的一次检查，确认调度成功后结束当前工作，不等待 Actions 完成。执行已调度的检查时直接进入检查步骤。
