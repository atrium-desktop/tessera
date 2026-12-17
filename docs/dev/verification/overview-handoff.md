# Tessera 任务总览交接 · 2026-12-17

## 接手前先确认

用户已暂停下一阶段的渲染性能优化。当前交接聚焦测试、可观测性和工程可靠性。下方待办是建议，需结合用户最新指令选择。不要仅凭这份文档发布版本、切换 VT、重启桌面或提交改动。

请在原有的两个工作区接手。交接时 Tessera 位于 `/data/projects/tessera-local`，HEAD 为 `8af5eb4b`，Optics 位于相邻的 `../optics`，HEAD 为 `df0a2f82`。**两边都有大量未提交和未跟踪的改动，HEAD 无法还原当前成果。** 其中混有其他任务的工作。只读核对后再按范围修改。跨机器转交需要另行保存两个工作区的实际文件，单独复制文档或 Git 补丁会漏掉未跟踪文件。

```sh
git status --short --untracked-files=all
git -C ../optics status --short --untracked-files=all
git diff --check
git -C ../optics diff --check
```

阅读两仓库适用的 `AGENTS.md`。Optics 要求命令有界、临时产物留在仓库外，禁止使用 Git stash、branch 和 reset。Tessera 当前通过被忽略的 `.cargo/config.toml` 使用相邻的 Optics 和动态库。工作区的 `Cargo.lock` 已被本地解析修改，勿将其作为正式锁文件提交。

## 建议优先处理

1. **发布一致性。** 已核实 Tessera 正式锁定的 Optics `v0.0.110`（提交 `fd309e34`）缺少 `UploadBuffer` 和新版 `Frame` 计时方法。先对照[本地联调和发布流程](../local-worktree.md#overview-dependency-check)核查所需 Rust 接口、C 头文件和库是否来自匹配版本。同一版本号不能证明相同源码。正式闭环需要包含这些改动的已发布 Optics、更新后的正式依赖图，以及无本地补丁的干净工作区构建和测试。当前尚未完成发布闭环。
2. **资源生命周期与异常恢复。** 先盘点覆盖，再补缺口。建议用固定负载反复开关总览、增删窗口、让客户端在上传途中退出，观察预热后及静置回收后的 FD、内存、上传缓冲区和 GPU 资源。先确认实际可用计数器，区分有界缓存和持续增长。固定显示模式、采样时点和重复次数，记录清理后能否再次正常运行。该专项尚未执行。
3. **可比性和回归。** 样本已记录工作负载，但仍需单独记录两仓库源码版本、未提交差异、硬件与驱动信息。按相同负载和观测开销重复对照，再定义回归阈值。其他候选包括视觉回归、多 GPU 厂商、显示器热插拔及真人触控板验证。

## 已完成的架构边界

- [ADR-0322](../../adr/0322-overview-layout-lifetime.md) 记录布局生命周期。主预览保留空间线索并分离可选目标，工作区缩略图按真实坐标和堆叠顺序呈现。布局、绘制和命中测试消费同一快照。
- [ADR-0323](../../adr/0323-shm-snapshot-storage.md) 记录 SHM 快照所有权。Tessera 管理窗口、损伤、合成策略和 KMS 翻转。Optics 管理上传存储、同步和 GPU 计时。参阅相邻仓库 `docs/adr/0206-retained-upload-buffers.md`、`docs/adr/0207-upload-batch-timestamps.md`。
- Optics 已处理计时嵌套超限、普通计时用满后保留独立上传结果、短缓冲区读取。Tessera 通过安全 Rust 接口读取，按表面和帧槽关联上一笔提交。交换链图像索引用于重绘历史。回归位于 Optics 的 `tests/gfx/integration/test_upload_batch.c`。
- [统一测试入口](../../../tests/e2e/desktop_automation/overview_profile.rs) 覆盖无头、私有嵌套、宿主嵌套和 DRM。旧 64×16 横条及其控制命令已移除。动态压测使用整窗更新，私有 Wayland 回归用居中 32×32 单步补丁验证局部损伤。不要恢复旧临时启动器。

## 复测与证据

以[验证指南](overview-pacing.md)和[指标定义](../triage/overview-pacing.md)为准。先跑无头和私有嵌套，核对实际执行了一项显式 profile。新版 `.sample` 首行是 `overview-profile-v1` 和 JSON，客户端计数排除了预热。原始日志及旧样本缺少该头，无法自动证明负载一致。CPU 预算、渲染间隔、GPU 命令跨度和物理翻转分别统计，禁止直接相加各阶段百分位。

- 最近测试流程改动后，16 项相关 E2E、4 项独立 Wayland 和 58 项 Python 测试通过。新版采样头实测过无头混合负载和私有嵌套静态负载。原生 DRM 沿用了以前的日志回放，尚未在新版采样头上重新实机采集。
- 此前 Optics Meson 测试 227 通过、2 跳过（dmabuf、validation）。全仓格式检查当时在 `libs/text/src/{layout,paragraph}.c`、`libs/ui/src/{patterns/palette,skin/label}.c` 报错。先核对现状，避免覆盖并行改动。
- 六份原生记录的 996 个动画间隔都有完整损伤数据。输入到目标合成时已经全屏，未出现后续扩大到全屏。这个结论仅覆盖过渡动画，无法证明静止场景行为或归因所有漏刷。64 窗口整窗更新仍未稳定达到 120 FPS。触控板主观手感及端到端延迟未验收。
- 本机可能仍有 `/tmp/rail/audit/` 的新版测试结果、`/tmp/rail/consolidate/{drm,finaldrm}/` 的旧原生样本及 `/tmp/rail/retain/` 的跨仓测试日志。这些是临时证据，随时可能消失。历史实验笔记 `work/overview-frame-profile.md` 被 Git 忽略。正式复测使用仓库指南。
- 上次测试已恢复原桌面。会话 ID 与 VT 的对应随登录变化。需要原生验证时遵循[隔离和恢复流程](automated-isolated-vt-drm.md)，重新确认当前会话及测试登录，保留现有桌面。测试入口本身不会自动切换或恢复 VT。
