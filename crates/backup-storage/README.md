# 多云盘备份基础层

现有 Android 相册、手动文件和 macOS 文件夹上传通过
`src-tauri/src/file_backup.rs::transfer_open` 使用百度驱动。调用方继续负责授权和
应用目录校验。上传在阻塞线程运行，沿用 4 MiB 分片和一次临时错误重试。
重试检查点只在本次调用中有效。

`Catalog` 使用独立 SQLite 文件。以平台用户 ID 标识账号，凭据只保存安全存储引用。
每个账号可有多个目标目录。扫描一项媒体后，用一次 enqueue 写入所选目标；
重复扫描保留完成记录。目录应由驱动规范化后写入。

## 后续接入

当前应用仍选择百度，生产调度器尚未启用 Catalog。接入时先将登录凭据按账号隔离，
再为后台任务增加原子认领、租约、稳定远端路径和断点持久化。next_pending 仅供查询，
不能用作并发认领。上传确认后才能调用 complete。随后增加 WebDAV 驱动和目标选择界面。

验证命令为 `cargo test --locked --manifest-path crates/backup-storage/Cargo.toml`。
测试覆盖拒绝未知驱动、事务回滚、账号和目录隔离、版本去重及重开数据库。
