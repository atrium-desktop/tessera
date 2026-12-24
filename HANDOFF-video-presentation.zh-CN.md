# Tessera × Optics 视频呈现交接

交接日期为 2026-12-24。本文供下一位 AI 直接接手，所有命令默认从 Tessera 仓库根目录运行。

## 修复后物理 DRM 验收完成（2026-12-24）

内屏 eDP-1，3072×1920、120 Hz、2 倍缩放。原生 30 fps SHM child，详细追踪开启。五轮 25 个区间均通过，记录器丢事件 0，提交重试 0。已返回 tty1。

- 固定左上角光标做旧、新、新、旧交叉对照。四轮均有热区动画。两次旧版均在图标发布分支记录一次 chrome_dirty 全屏损伤，两次修复版均为零。每轮全屏损伤评估总数依次为 3、2、2、3。
- 当前工作区最终构建另测每段 3 秒。静态 mapped 时应用不更新，桌面提交 17 次。clear 的外围采样窗口内有 90 次应用反馈翻页和 1 次仅面板反馈翻页，后三段每段 90 次应用反馈翻页。该构建另含工作区的初始光标居中变动，因果对照以上述四轮为准。
- 记录位于 `target/presentation/2026-12-24-audit-ZaDiEM/` 下的 `physical-checks.txt`、`physical-flips.txt` 与对应日志。没有测量实际瓦数或 Chrome 播放质量。

## 原生验收与启动期额外提交（2026-12-24）

- 已提交 `5e2542c3`、`b8f03b51`、`ca2ee987`。工作区另有独立的初始光标居中及头像等变动，未纳入上述提交。原始数据在 `target/presentation/2026-12-24-audit-ZaDiEM/`，二进制摘要见 `binaries` 和 `final-binaries`。
- 原始 31/41 只有汇总。相同 3072×1920、120 Hz、2 倍缩放、30 fps SHM child 在物理屏幕复现首段 30/41 和 90/103。以单输出翻页序号和时间戳关联反馈，第一轮外围采样窗口内发现 13 次仅面板反馈、26 次仅客户端反馈、4 次两者共用翻页，前约 130 ms 面板连续更新。外围区间与记录器不等长，不能把这 43 次翻页等同于记录器的 41 次提交。3 秒样本后三段均为 90/90，没有持续按面板刷新率重绘的迹象。
- `bench` 先保留一秒 `mapped` 静态首图，两端序号均为 1，然后四段播放。旧脚本按 phase 选行。独立的呈现与计数器证据看 ADR-0345。引擎活动率按 `engine_ms / sample_ms` 计算。下文以前使用记录器时长算出的历史比例仅供参考。
- 诊断副本仅改变起始指针位置。左上角可触发 HotZones，居中未触发。旧逻辑中 `cornerB` 通过临时调用点追踪定位到 `iteration/probes.rs` 的目录图标上传完成分支。此时热区仍在参与合成，图标更新误触发全屏 damage。修复后保留缓存失效，只为参与当前绘制的 AppPicker、Vista 或 Reel 请求该次重绘。两轮热区对照 `patchA`、`patchB` 均未观察到 chrome_dirty。临时定位代码已移除。不能据此给历史某次缺少调用点的全屏重绘作唯一归因。
- 最终无追踪 headless 的 3 秒播放记录为 90/91、90/90、90/90、90/90，静态首图时应用新增 0 帧、桌面提交 19 帧。独立追踪 `patchA` 和 `patchB` 中，所有 31 次桌面提交的播放段均有一次面板缓冲提交，30 次的播放段均无面板提交。无追踪样本无法逐帧确认。不要把 90/90 设成硬门禁。
- 最终检查包括 466 项 Shell 测试、13 项运行器测试、10 项 E2E、14 项翻页和合成契约。另验证了工作区的光标初始化测试。本轮没有重测 Chrome、RAPL 或实际抖音页面。

## Render 归因与功耗测量（2026-12-24）

上一阶段已经提交为 `9bf35fa6` 和 `f8696e02`。本轮沿用同一组二进制，使用同一内屏模式、相同本地视频与浏览器。关闭详细追踪，JSON 日志级别 info。用户从独立终端启动每 100 ms 只读 RAPL 采样。仅保留测试期间数据。功率按单调时间插值到页面采样标记，分域计算能量差除以时长。域之间不可相加。平台 psys 不能替代插座功率，uncore 也不能用于给单进程计费。

物理 A/B/B/A 对照按 Dock 修复前、后、后、前进行。窗口稳定段均提交 60 个合成帧，全屏稳定段均提交 60 个直接扫描帧。每组的引擎忙时除以记录器时长，再对四轮取平均。

| 60 Hz 内屏 | Chrome Video | Chrome Render | Tessera Render |
|---|---:|---:|---:|
| 窗口稳定段 | 0.839% | 1.687% | 5.616% |
| 全屏稳定段 | 0.910% | 2.853% | 0% |
| 暂停 | 0% | 0% | 0% |

相同分辨率的虚拟输出另作隐藏、可见、可见、隐藏对照。两次隐藏时稳定段仍解码 60–61 帧，Video 活跃，Chrome Render 和桌面提交为零。恢复可见后 Chrome Render 恢复，支持显示视频需要客户端额外绘制的判断。虚拟可见阶段有丢帧，不能外推物理表现。

四轮有 958 个连续能耗样本和 378 次供电状态采样。播放 1–7.7 秒范围内，窗口与全屏 uncore 平均值分别为 0.277 W、0.049 W，但页面尺寸和呈现路径同时变化。旧版与新版窗口平台功率配对差分别为 +13.507 W 和 −0.436 W，CPU 核心功率差分别为 +10.331 W 和 −0.379 W。后台 CPU 活动波动显著，不能据此声称 Dock 修复带来确定的瓦数收益。

证据位于 `target/presentation/2026-12-24-energy/`，参考 engines.csv、watts.csv、quality 和 comparison.txt。方法见[验证指南](docs/dev/guides/verification/presentation-scenarios.md)。

### 同一全屏视口隔离直扫收益

第二组独立对照使用同一新版二进制。每轮先窗口后全屏，设置 TESSERA_PRESENTATION_MODE 为 composite、auto、auto、composite。全屏 CSS 视口均为 1536×960，物理输出为 3072×1920、60 Hz。每轮全屏稳定段均为 60 次对应路径提交，全屏累计 0/988 丢帧。窗口对照两轮各在首个采样点前丢 1 帧。

| 全屏稳定段，2 秒 | Chrome Video | Chrome Render | Tessera Render | RAPL uncore |
|---|---:|---:|---:|---:|
| 强制合成 | 0.972% | 3.016% | 7.910% | 0.502 W |
| 自动直扫 | 0.890% | 2.742% | 0% | 0.051 W |

两对稳定段 uncore 降幅为 0.489、0.414 W。扩展到视频第 1–7.7 秒内的约 6.6 秒，降幅分别为 0.565、0.384 W，平均 0.474 W。该域来自本机 RAPL 的 intel-rapl:0:1，不能直接解释为独立 GPU 功耗。暂停全屏四次均不超过 0.0005 W。播放区间平台 psys 降幅为 9.048、0.880 W，CPU core 同期变化为 6.008、−0.202 W，窗口对照的平台变化方向也不一致。不能可靠估计整机节电量。391 次供电状态采样中限频状态有 62 次为 1。两种策略都保留 Chrome 的客户端 Render，直扫消除了 Tessera 针对该全屏页面的合成开销。没有证据支持专门修改 Chrome 路径。

第二组在 `target/presentation/2026-12-24-energy/policy/`，其 before 代表强制合成，after 代表自动策略。与父目录中按版本区分的 before、after 含义不同。运行 `python3 validate.py`、`python3 engines.py before60-1 after60-2 after60-3 before60-4`、`python3 energy.py` 和 `python3 compare.py` 可复算。采集结束已返回 tty1。

## 固定供电条件下的 GPU 与翻页对照（2026-12-24）

用户补充上一阶段测试中调高过供电功率。缺少变更时刻和原始功率记录，撤回用上一阶段 7 → 21 次长间隔判断版本优劣的依据，保留单帧时序事实。本轮已自动返回 tty1，未修改电源设置。

复用上次带 acquire 追踪的 Dock 收尾修复前后两组二进制。两版均已使用 DRM 翻页反馈。相同测试器、Chrome 159.0.8154.112、本地 30 fps 视频和内屏 3072×1920@60、2 倍缩放。按旧、新、新、旧各启动隔离会话，统一 JSON 和 app_frame、scanout、flip_detail、shell_frame、gpu_frame 追踪，不开浏览器内部追踪。375 次约 250 ms 间隔的采样均为 AC 在线、USB-C 20 V / 3.25 A、balanced、CPU balance_performance，电池未充电。65 W 是协商上限。GT0 限频状态有 12 个采样为 1，采样频率无法确定具体帧的限频状态。

1993 条反馈均匹配对应翻页，8 个表面序列有 1985 个相邻间隔。Chrome 暂停前累计丢帧合计 0/1971。窗口稳定段 236 个间隔和全屏稳定段 236 个间隔均跨两个刷新周期。窗口稳定段 GPU recorded 中位数 1.814 ms，P95 3.259 ms，GPU 提交返回到渲染 fence 信号中位数 2.222 ms。KMS 调用返回距翻页中位数 12.878 ms，渲染就绪距翻页中位数 10.730 ms，最小 3.767 ms。全屏稳定段均直接扫描。

三次约 50 ms 的间隔均在旧版早期。按前一次根表面呈现序号加二核对目标，均在 KMS 调用前已错过。内容更新未必是新的视频帧。

| 末端 DRM 序号 | KMS 调用开始晚于目标 | GPU recorded | 定位 |
|---|---:|---:|---|
| 4526248 | 1.468 ms（目标估算） | 1.628 ms | 窗口提交间隔 43.621 ms，抵达余量 4.235 ms，CPU 记录至提交返回 5.166 ms，其中提交调用 3.107 ms。 |
| 4526778 | 0.979 ms | 1.944 ms | 全屏切换时仍在合成，帧 329 开始渲染后 0.510 ms 输入 fence 才发信号，缓冲在帧 329 提交后提升，等到下一次输出可用。 |
| 4530303 | 0.393 ms | 1.803 ms | 两次 Dock 收尾翻页插入。帧 90 的 KMS 调用返回后约 0.68 ms 新缓冲才抵达。该目标刷新已被面板占用。 |

新版两轮均无超过 45 ms 的间隔。从首个页面标记后 1 s 至暂停结束，窗口面板提交依次为 1、0、0、2。结果支持收尾修复。短测不能证明供电是历史波动的唯一原因，也不能解出驱动内部锁存截止时间。现有证据不支持增加固定提前量或等待输入缓冲。条件允许时可对自然复现的提交慢路径再按 CPU 记录和提交调用拆分。

证据位于 `target/presentation/2026-12-24-deadline/`。在该目录依次运行 `python3 attribute.py before60-1 after60-2 after60-3 before60-4` 与 `python3 deadline.py`。参考 summary.txt、deadline.csv、power.csv、binaries.txt 及各轮的 iterations 和 log。详见[验证指南](docs/dev/guides/verification/presentation-scenarios.md)。

## Acquire fence 与 Dock 独立提交（2026-12-24）

已返回 tty1。沿用同一台内屏、Chrome 159.0.8154.112 和 30 fps 本地片源。关闭浏览器内部追踪。两轮均按 60、120 Hz 顺序执行，每组一轮窗口与全屏。首轮 120 Hz 窗口有四条提交记录被多进程文本日志交错破坏，已断开对应的间隔，不补值。复测开启 TESSERA_LOG_FORMAT=json，997 条反馈完整匹配。追踪格式和系统负载可能影响短测，不能据此估计性能收益。

沿用现有应用追踪。对确实进入等待队列且信号可测的缓冲，按 latched_ns 减 acquire_signal_mono_us × 1000 估算信号到缓冲提升的时间。包含事件分发及状态更新。无等待或时间戳不可得的缓冲单列。面板侧记录参与损伤计算的组件，结合 panel_buffer 和 shell_panel=true 确认实际提交及翻页。

| 窗口 | 首轮 → 复测，信号到提升中位数 / P95（ms） | 首个页面标记后 1 s 至暂停结束的面板缓冲数 | 根表面间隔 >45 ms |
|---|---|---|---|
| 60 Hz | 0.087 / 0.312 → 0.121 / 0.156 | 1 → 0 | 7 → 21 |
| 120 Hz | 0.189 / 0.433 → 0.092 / 0.232 | 2 → 0 | 1 → 0 |

首轮额外提交来自 Dock 动画结束后遗留的固定三帧损伤计数。改为只报告收尾那一帧，Optics 按实际换入图像的历史损伤修复，保留悬浮窗越界区域的独立退场处理。详见 [ADR-0180](docs/adr/0180-single-pass-chrome-fades-backdrop-allocation-decoupling-and-dock-prepass-coherence.md)。未改变生产调度或同步策略。

60 Hz 窗口复测的 21 个长间隔中，20 个没有面板翻页插入。17 个有 acquire 信号记录，信号到提升最长 0.148 ms，另外 4 个未进入暂存队列。以此前一次呈现加两个刷新周期为参考，20 次渲染就绪余量不超过 1 ms（包括已超时）。这项估计不能代替内核锁存时间。120 Hz 窗口最大提升延迟 6.512 ms 对应 16.668 ms 的根表面间隔，不能用全局极值解释长帧。

所有初段与稳定段浏览器丢帧增量均为零。60 Hz 窗口首个测量点之前累计丢帧从 1 增至 5，复测时出现一次 159.927 ms 的 Wayland 带缓冲提交间隔，对应 166.663 ms 的翻页间隔，间有 8 次面板更新。未启用浏览器内部追踪，无法确定提交空档原因。暂停时最后一个视频缓冲在暂停标记前 8.58 ms 抵达，标记后 5.07 ms 翻页，接下来约 2.15 s 无新翻页。下一步若继续，优先同一日志格式重复测量 60 Hz 窗口的启动提交空档及合成就绪余量，避免仅凭一次测量修改等待策略。

证据在 `target/presentation/2026-12-24-acquire/`。该目录下运行 `python3 attribute.py before60 before120 after60 after120` 和 `python3 summary.py`，结果见 report、summary.txt 与各组 timing.csv。这里的 before 和 after 均已对齐 DRM 翻页，区别是 Dock 收尾处理与日志格式。

## 五次长帧归因（2026-12-24）

呈现反馈修复已提交为 `0eced816`，分段采样与虚拟模式对照为 `fae3332e`。复用下面四组中的新版原始记录，无需切换桌面。1005 次提交在四个独立窗口序列中形成 1001 个相邻间隔。按同一根表面相邻呈现间隔 >45 ms 筛出以下五例。这个阈值仅用于筛选本次 30 fps 片源。窗口启动期的根缓冲更新不一定对应新的视频帧。

| 模式与末端 DRM 序号 | 呈现间隔 | Wayland 提交间隔 | 主要证据 |
|---|---:|---:|---|
| 60 Hz 窗口 4133076 | 49.991 ms | 33.239 ms | 面板帧 99 已在途，视频缓冲可用后约 10.12 ms 才分发面板翻页，再过 1.49 ms 开始提交帧 100。 |
| 60 Hz 窗口 4133330 | 50.002 ms | 33.455 ms | 提交至缓冲提升 5.161 ms，提升至 KMS 调用 1.216 ms，调用返回至渲染就绪 5.351 ms。 |
| 60 Hz 窗口 4133392 | 50.003 ms | 33.710 ms | 上述三段为 4.872、1.523、4.826 ms。 |
| 120 Hz 窗口 4137725 | 58.334 ms | 41.516 ms | 启动期缓冲提升用时 13.429 ms，提升后 9.636 ms 才开始 KMS 提交。期间四次其他翻页，前三次有面板反馈，第四次为帧 61。 |
| 120 Hz 全屏 4139269 | 66.666 ms | 63.759 ms | Chrome 后端帧 61 在浏览器内部多等了约 28.5 ms。Tessera 收到缓冲后 0.455 ms 开始 KMS 提交，8.903 ms 后翻页。 |

60 Hz 窗口后两例，按前一次视频翻页加两个刷新周期估计，渲染就绪距目标分别仅剩 0.676 和 0.642 ms。同一组按时呈现的 33 ms 间隔最小余量约 1.38 ms。两次均无额外翻页，缓冲提升后很快提交，延迟集中在获取输入缓冲和合成完成两个区间。提升时间含服务端观察延迟，渲染就绪时间含排队。没有内核锁存截止点，不能凭这两例判定驱动异常或设定固定提前量。

120 Hz 全屏用 display_trace_id 对齐 Chrome 的 STEP_BUFFER_SWAP_POST_SUBMIT 与 STEP_BACKEND_SEND_BUFFER_SWAP。同一段追踪中 151 对完整样本的中位数为 0.366 ms，帧 61 为 28.908 ms（最大值），前一帧为 0.319 ms。前后两次后端发送相隔 63.571 ms，后一次距服务端提交仅 0.286 ms。跨进程按顺序和时间关联。延迟已出现在 Chrome 发送前，具体等待原因未知。120 Hz 窗口则在开始播放时多次聚合同一视频帧，Chrome 记录一次 VideoFramesDropped，不能直接等同于某次 DRM 丢帧。

本地证据位于 `target/presentation/2026-12-24-flip-feedback/`。在该目录运行 `python3 attribute.py` 和 `python3 detail.py`，参见 attribution.txt、detail.txt、各模式的 CSV、render 与筛选后的 pipeline 记录。若需要继续定位，优先在 60 Hz 窗口核对 acquire fence 的实际信号时间和服务端提升时间。保持生产调度策略不变。

## DRM 翻页反馈与 Chrome 物理对照（2026-12-24）

已返回 tty1。按 [ADR-0196](docs/adr/0196-compositor-side-presentation-time-feedback.md) 在提交时锁定采样对象及输出，由对应 CRTC 翻页完成触发 presented。沿用原帧回调节奏，软件输出保留软件时钟。以下结论更新上一节的待验证假设。

同一测试器和本地 30 fps 片源，Chrome 159.0.8154.112，eDP-1 3072×1920、缩放 2。每种组合一轮完整样本，顺序为旧 60、新 60、新 120、旧 120。首次查询输出过早和一次 Chrome 版本查询退出 139 的不完整运行已排除。重跑 120 Hz 两组时使用单独查询的同一版本号。窗口均合成，全屏均直接扫描。下表为 Chrome 丢帧 / 总帧，初段约 0.3–2.3 秒，后段约 4.2–6.2 秒，累计含采样前和区间外的帧。

| 场景 | 初段 旧 → 新 | 后段 旧 → 新 | 暂停前累计 旧 → 新 |
|---|---|---|---|
| 60 Hz 窗口 | 5/61 → 0/60 | 3/61 → 0/60 | 10/247 → 0/247 |
| 60 Hz 全屏 | 5/60 → 0/60 | 3/59 → 0/60 | 15/246 → 0/248 |
| 120 Hz 窗口 | 0/63 → 0/63 | 1/61 → 0/60 | 3/246 → 1/247 |
| 120 Hz 全屏 | 0/62 → 0/60 | 1/60 → 0/63 | 2/247 → 0/247 |

新版 Chrome 的 1005 次带缓冲提交均有反馈。按内核序号低 32 位和翻页时间匹配并复核 frame，全部一致，flags=7，sent_ns 均在事件分发之后。内核事件时间可比准备发送的时刻靠后至多 0.757 ms，保留原值。旧版用提交返回到软件反馈间隔小于 2 ms 的唯一候选匹配，60 Hz 后段窗口和全屏反馈分别提前 17.94、12.06 ms（中位数）。新版对应时间差均为零。Chrome 前 4 秒 Render 的视频时间跳跃超过 40 ms 的次数从窗口 4、全屏 7 降至均为零。

60 Hz 后段窗口、全屏的缓冲抵达间隔中位数从 34.71、35.23 ms 收敛到 33.31、33.30 ms。相邻视频翻页间隔超过 45 ms 的次数从 15、13 降为 1、0。新版窗口仍有一次 50 ms 后接短间隔，120 Hz 全屏初段也有一次约 67 ms，120 Hz 窗口累计的一次丢帧在首个采样点之前。可见反馈时机是该配置的重要影响因素。单轮短测不能证明所有环境都无卡顿，也没有验证真实抖音或功耗。

逐帧复核见 long.txt。新版 60 Hz 窗口后段这次长间隔中，Chrome 缓冲抵达间隔为 33.45 ms，提交返回和渲染就绪分别早于翻页 22.70 和 17.34 ms。可继续检查 KMS 锁存截止时间，单凭就绪时间无法确定错过翻页的原因。120 Hz 全屏初段 66.67 ms 的长间隔中，客户端缓冲抵达间隔已达 63.76 ms，抵达到翻页仅 8.90 ms。两者应分别归因。

本机筛选证据、脚本及统计位于 `target/presentation/2026-12-24-flip-feedback/`。在该目录执行 `python3 check.py after60 after120`、`python3 compare.py before60 after60 before120 after120` 和 `python3 phase.py */*.json`。Chrome 仅用于可选归因，常规回归使用原生协议测试。

## 内屏与虚拟输出时钟对照（2026-12-24）

已从 tty3 自动返回 tty1。相同本地片源、Chrome 159.0.8154.112、3072×1920、2 倍缩放。只给隔离 DRM 会话写入临时配置，从 display list 核对 eDP-1 实际模式。每个物理模式只测一轮，先 120 后 60 Hz。虚拟输出可用 `tessera-presentation chrome --headless-output 3072x1920@60@2.0` 复现，改用 120 比较。窗口与全屏均提交 AB24 根缓冲，内屏窗口全部合成、全屏全部直接扫描，未出现提交重试。表中为约 4–6 秒区间的浏览器丢帧 / 总帧及暂停时累计值。

| 后端 | 窗口后段 | 全屏后段 | 窗口累计 | 全屏累计 |
|---|---:|---:|---:|---:|
| 内屏 60 Hz | 8/60 | 5/60 | 24/246 | 17/246 |
| 内屏 120 Hz | 0/60 | 0/59 | 2/247 | 1/247 |
| 虚拟 60 Hz | 6/60 | 5/59 | 21/245 | 21/246 |
| 虚拟 120 Hz | 0/60 | 1/61 | 3/244 | 3/244 |

两次 DRM 运行共 964 个 Chrome 带缓冲提交均有软件采样反馈。内屏 60 Hz 后段窗口和全屏的缓冲抵达间隔中位数为 37.91、37.40 ms，超过 30 fps 的 33.33 ms 周期。抵达到反馈中位数仅 1.85、1.56 ms。按同一输出、提交返回时刻和反馈时刻匹配单一翻页，直接扫描的 frame=0 不能单独作键。反馈早于实际翻页的中位数为 12.65、11.25 ms。窗口 51 个翻页间隔中 15 个长约 50 ms，全屏 54 个中 11 个长约 50 ms。120 Hz 后段仍有 4 个约 58 ms 的窗口间隔和 1 个约 67 ms 的全屏间隔，对应客户端缓冲抵达间隔已达 62.9–64.4 ms。浏览器零丢帧不保证实际呈现平滑。

本次物理浏览器内部追踪未落盘。另在同尺寸虚拟输出用 5 秒 Chrome 追踪对比。视频头 4 秒，60 Hz 窗口和全屏的 VideoFrameSubmitter::OnBeginFrame 间隔中位数为 37.21、37.71 ms，120 Hz 为 33.18、30.92 ms。在首个 Render 后 1–3.8 秒，仅保留相邻 BeginFrame 间恰有一次应用采样反馈的区间，60 Hz 分别有 51/73、50/76 的下一次 BeginFrame 距反馈接近整刷新周期（误差 ≤1 ms），120 Hz 分别为 62/82、73/80。支持反馈相位与浏览器调度相关，无法单独证明因果。关闭详细追踪再测虚拟后段，60 Hz 丢 7/59、5/60，120 Hz 丢 0/59、0/60。

结论适用于这台机器和这个 Chrome 版本。虚拟时钟和窗口合成都不是复现的必要条件。避免用固定延迟、降低刷新率或跳过反馈掩盖问题。下一步优先隔离客户端 BeginFrame 定时与软件采样反馈、真实翻页的相位关系，保持现有生产调度直至验证因果。筛选后的证据及分析脚本在 `target/presentation/2026-12-24-clock-comparison/`，参见 timing.txt 与 begin-frame.txt。方法见[验证指南](docs/dev/guides/verification/presentation-scenarios.md)。

## Chrome 视频丢帧分段归因（2026-12-24，基于 35608ef9）

本地 Google Chrome Flatpak 159.0.8154.112、全新临时配置、私有 headless 1280×720、640×360 H.264 30 fps。没有切换 VT。运行 `target/debug/tessera-presentation chrome --repeat 3`，每次依次启动窗口和全屏。报告保留 v2 公共结构，Chrome 原来的 playing 改为 startup、steady，另有 paused。每段采集 2 秒。按媒体时间在就绪后、4 秒后和 8 秒暂停后分别取样。前两段之间有空档，累计值取暂停段的 dropped_before / total_before，包含解码预读，不等价于实际显示帧数。

| 60 Hz 三轮合计 | 启动段 | 后段 | 暂停前累计 |
|---|---:|---:|---:|
| 窗口 | 12/183 | 14/177 | 58/739 |
| 全屏 | 16/181 | 12/178 | 61/742 |

**首个可见的丢帧点在 Chrome 选帧。** 单独开启 Chrome media、viz、benchmark、cc 追踪与 Tessera app_frame 日志。窗口与全屏各得到 260 个连续的解码时间戳。对相邻 VideoRendererImpl::Render 记录间跳过的时间戳做集合核对，两种模式各有 18 个已解码的 PTS 缺失，且均未出现在 VideoFrameSubmitter::SubmitFrame。跳过的帧至少提前约 368 / 399 ms 解码完成。Chrome VideoFramesDropped 计数分别为 19 / 18，窗口仍有 1 帧不能用相邻选帧间隙解释。无需假定解码或桌面提交与视频帧一一对应。

**Wayland 与 Tessera。** 同一次追踪按窗口、表面、尚未完成的反馈 ID 关联，完成后允许 ID 复用。窗口 234/234、全屏 227/227 个带缓冲提交均收到反馈，序列号各自唯一，未见 discard 或 supersede。后段提交到软件采样反馈的 p95 约 6.87 / 6.12 ms。单开桌面追踪也有 234/234、223/223。不能外推到物理翻页。没有证据显示此次丢帧发生在 Tessera 接收缓冲之后，反馈节奏仍可影响下一次选帧。

**隔离对照。** 临时将相同大小的虚拟输出改为 120 Hz，两轮前后段均为零丢帧，窗口累计仍丢 7/493，全屏 0/493。另在隔离实验构建中保持 60 Hz、隐藏 wp_presentation 全局，两轮累计仍丢 37/493、54/493，重新公布后单轮 25/245、20/246。关闭反馈不足以消除丢帧。两种实验改动均已撤销。刷新率变化会同时改变客户端时钟和合成调度，现有对照无法分离二者的因果权重。没有测量物理 DRM、抖音或功耗。

最终运行器单次复验，隐藏视频时窗口和全屏均累计 0/244，解码持续。恢复可见后分别丢 22/247、19/247。对应 hidden 和 final 记录。

本机记录位于 `target/presentation/2026-12-24-chrome-phases/`。baseline 为 60 Hz 三轮，fast 为临时 120 Hz，without / with 为反馈对照，probe 为桌面追踪，viz-probe 同时追踪浏览器。*.chrome.jsonl 仅保留目标事件及时间戳，*.wayland.log 保留测试应用事件。*.markers 是接收浏览器日志时的单调时间戳和页面计数，含日志传输延迟。[测量方法](docs/dev/guides/verification/presentation-scenarios.md)。

## 原生门禁收敛（2026-12-24）

[ADR-0345](docs/adr/0345-presentation-test-runtime.md) 与[验证指南](docs/dev/guides/verification/presentation-scenarios.md) 已同步。直接调用 `tessera-presentation`。移除旧 Python 转发入口和 `--bin-dir`，JSON Lines 升级到 v2，删除 `incomplete_trace_losses`。每个阶段只采一次。事件丢失、计数不一致或截短均失败，分析时必须核对退出码。映射、播放起点、暂停、移除和重挂均等目标提交的呈现反馈。暂停等待最后一帧，移除等待父表面，普通播放帧无需等待呈现。每个像素检查点只截图一次。反馈仅说明 Tessera 提交时采样了表面，物理翻页仍需 DRM 数据。

只在 PATH 提供 dbus-daemon，4 项呈现 E2E 通过。私有 headless 输出配合 /dev/dri/card1 分配缓冲，16 组 64 段均为 1000 ms，无追踪事件丢失。首次运行期间重建可执行文件导致路径失效，舍弃该次部分输出，分开构建和运行后完成验证。其余 E2E 35 项通过，按原配置忽略 Vista 性能采集与物理双屏镜像。未切换 VT。结果保存在 `target/presentation/2026-12-24-strict/`。

可选 mpv 两路径均通过。Chrome 159.0.8154.112 在本地片源的首个就绪区间采样，未跳过播放初期。与矩阵并行时窗口和全屏分别报告丢 5/60、3/62 帧。单独运行的约 2 秒样本如下，Render 和 Video 为 Chrome GPU 进程的引擎累计毫秒数。各次暂停均无解码增量和桌面提交。

| 场景 | 解码增量 | 浏览器丢帧 / 总帧 | Render ms | Video ms | 桌面提交 |
|---|---:|---:|---:|---:|---:|
| 窗口可见 | 62 | 3/62 | 41.87 | 35.62 | 65 |
| 窗口隐藏视频 | 60 | 0/60 | 0.36 | 39.30 | 14 |
| 全屏可见 | 60 | 4/60 | 45.45 | 41.26 | 56 |
| 全屏隐藏视频 | 60 | 0/60 | 0.00 | 37.35 | 0 |

隐藏时 Video 仍活跃，Chrome Render 接近零，支持可见视频绘制产生额外 GPU 工作的判断。窗口隐藏仍有 14 次桌面提交。浏览器计数与桌面提交各有采样边界，不能相减推断丢帧。此轮无法确定丢帧位置、稳态性能、物理输出、抖音实况或功耗收益。

## 无浏览器回归与可选应用验证（2026-12-24）

[ADR-0345](docs/adr/0345-presentation-test-runtime.md) 已明确依赖边界。常规验收运行 `cargo test -p tessera-tests --test e2e presentation::`，预构建见[指南](docs/dev/guides/verification/presentation-scenarios.md)。原有 root、child 与新增 layer、cropped 共用客户端、控制协议、采集器和像素参考。layer 用透明单像素根承载整页子表面，cropped 用 wp_viewport 截取中央 240×180。后者直接测试已提交的源矩形，不能推断 Chromium 内部是否创建它。移除 layer 子表面时根切换为已知蓝色，避免把墙纸作为像素基准。

本机 PATH 仅保留 dbus-daemon，4 项原生呈现 E2E 通过。16 组扩展矩阵使用 /dev/dri/card1 分配 DMA-BUF，在私有 headless 输出完成 64 段测量，无追踪事件丢失。没有切换 VT，不能据此推断物理平面命中率。10 项运行器单测、Clippy、格式、ADR、文档和依赖边界检查通过。

可选 chrome 子命令保留 Flatpak 默认入口，也可通过 --browser 指定兼容可执行文件。运行器检查测试页标题并记录启动方式、版本与应用 ID。本机默认入口和指定 google-chrome 脚本均指向同一 Flatpak Google Chrome 159.0.8154.112，未验证另一种发行包。记录在 `target/presentation/2026-12-24-native-contracts/`。

同目录的 chromium-overlay-diagnostics.patch 仅供 Chromium 320e043c27115e490236803d38a3bac84239eff5 源码诊断，为 CanHandleCandidate 的七个返回点添加拒绝原因和候选字段。已对该版本文件完成补丁应用和反向恢复校验。当前没有完整 Chromium 构建树，未编译运行此补丁。发行版的拒绝分支仍以证据边界为准，补丁和浏览器均不参与常规回归。

## Chrome 候选筛选复验（2026-12-24，修正下节测试页）

继续使用下节的 Chrome 版本、私有 headless 桌面和本地 BT.709 片源。只在临时 Chrome 配置中启用委派并停用分数缩放。没有修改 Tessera 生产路径，没有切换 VT。

**测量修正。** 旧页的行内 video 在基线下多占 4 CSS 像素。全屏 1280×720 时文档高 724，出现双向滚动条，可用区域仅 1265×705。窗口内容区 1018×571 时实际可用 1003×556。下节旧样本仍支持解码和绘制分离的判断，不宜当作无遮挡全屏的性能基线。运行器现采用块级布局，记录 `details.viewport_css_px`，要求测量首尾无滚动且视频元素覆盖相同视口。临时还原旧布局后按预期拒绝，未输出任何有效样本。

**定位。** 读取 Chromium 内部 UMA 追踪的提出、尝试、失败和提升计数。旧页将三种策略分开运行时，仅 underlay 提出候选。仅改为块级布局后，视口完整，窗口与全屏分别从每次尝试 1 种变成 2 和 3 种。以下按播放后 1 至 4 秒内的尝试事件计数，跨边界的提出与尝试事件不强行配对。一次尝试多种策略可对应同一个视频纹理。

| 实验页面 | 窗口处理次数 × 每次尝试 | 全屏处理次数 × 每次尝试 | 成功提升 |
| --- | ---: | ---: | ---: |
| 旧布局 inline | 88 × 1 | 84 × 1 | 0 |
| 块级布局 block | 86 × 2 | 88 × 3 | 0 |

块级全屏触发 Chromium [WaylandOverlayManager 的零层级检查](https://chromium.googlesource.com/chromium/src/+/320e043c27115e490236803d38a3bac84239eff5/ui/ozone/platform/wayland/gpu/wayland_overlay_manager.cc#39)。同桌面默认 DMA-BUF 反馈包含 NV12 的 X_TILED、4_TILED、LINEAR。Chrome 只提交透明根和整页 AB24 子表面。失败位于浏览器的 Wayland 候选检查，尚未将独立视频交给 Tessera。

**裁剪是有源码依据的阻挡条件。** [视频源](https://chromium.googlesource.com/chromium/src/+/320e043c27115e490236803d38a3bac84239eff5/third_party/blink/renderer/platform/graphics/video_frame_resource_provider.cc#130)初始不带裁剪。[聚合器](https://chromium.googlesource.com/chromium/src/+/320e043c27115e490236803d38a3bac84239eff5/components/viz/service/display/surface_aggregator.cc#1049)合并嵌入表面时加入裁剪。[候选工厂](https://chromium.googlesource.com/chromium/src/+/320e043c27115e490236803d38a3bac84239eff5/components/viz/service/display/overlay_candidate_factory.cc#414)复制裁剪矩形，[Ozone](https://chromium.googlesource.com/chromium/src/+/320e043c27115e490236803d38a3bac84239eff5/components/viz/service/display/overlay_processor_ozone.cc#87)将其传给 [Wayland 检查](https://chromium.googlesource.com/chromium/src/+/320e043c27115e490236803d38a3bac84239eff5/ui/ozone/platform/wayland/gpu/wayland_overlay_manager.cc#88)。即使矩形覆盖整个画面，只要仍存在就足以被拒绝。发行版日志没有逐项输出候选字段，无法确认是否还命中了更早的条件。若继续到精确分支，应在对应 Chromium 源码的 CanHandleCandidate 中记录拒绝原因，保留区域裁剪语义。不要用去掉裁剪或强制通过检查作验证。

本机精简证据位于 `target/presentation/2026-12-24-chrome-candidates/`。evidence.jsonl 记录实验布局、策略和协议。check.jsonl 复核集成后的测试页，取播放后 1 至 3 秒。两轮各有一侧 Chrome 追踪文件未完整落盘，分别使用 fixed 全屏、fixed2 窗口的完整记录。两者各 56 次处理，每次分别尝试 3、2 种且均未成功。未用缺失记录推断空闲。

默认参数无追踪复测见 showClean 和 hideClean。窗口与全屏可见播放分别丢 0/63 和 2/63 帧，Chrome Render 为 65.33 和 71.16 ms。隐藏播放仍有 Video 活动，Render 为 0.50 和 0 ms。隐藏窗口采样期间另有独立负例测试启动，本次只验证功能和归因方向，不作优化收益对比。

## Chrome 视频层与 GPU 归因（2026-12-24）

本阶段收敛 Tessera 平面策略，保留 ADR-0346 的边界。测试使用同一正式工作区构建的私有 headless 桌面，1280×720、60 Hz、缩放 1，Flatpak Chrome 159.0.8154.112-1，窗口与 kiosk 各用独立临时配置。仅播放本地无音轨 H.264。未改桌面配置或浏览器默认参数。可复测的可见性对照已集成到[呈现运行器](docs/dev/guides/verification/presentation-scenarios.md)。

### 从解码到 Wayland

Chrome 追踪的 revision 为 `320e043c27115e490236803d38a3bac84239eff5`。该版本[默认关闭 WaylandOverlayDelegation](https://chromium.googlesource.com/chromium/src/+/320e043c27115e490236803d38a3bac84239eff5/ui/ozone/common/features.cc#11)。[委派判断](https://chromium.googlesource.com/chromium/src/+/320e043c27115e490236803d38a3bac84239eff5/ui/ozone/platform/wayland/host/wayland_connection.cc#558)还要求未绑定分数缩放管理器、存在单像素缓冲区协议。[Ozone](https://chromium.googlesource.com/chromium/src/+/320e043c27115e490236803d38a3bac84239eff5/ui/ozone/platform/wayland/ozone_platform_wayland.cc#405)另检查 viewporter。即使实际缩放是 1，协议绑定仍会生效。

使用临时 Flatpak 启动参数 `--enable-features=WaylandOverlayDelegation` 与 `--disable-features=WaylandFractionalScaleV1` 做 2×2 对照。保持服务端不变，记录 Wayland 客户端日志与 Chrome 启动追踪。下表两种窗口模式结果一致。独立视频层需要确认实际附着的缓冲区内容，不能只计子表面。

| 启用委派 | 停用分数缩放 | NV12 SharedImage 有 Scanout | Wayland 实际提交 |
| --- | --- | --- | --- |
| 否 | 否 | 否 | 根表面整页 AB24 |
| 是 | 否 | 否 | 根表面整页 AB24 |
| 否 | 是 | 否 | 根表面整页 AB24 |
| 是 | 是 | 是 | 透明单像素根表面和一个整页 AB24 子表面 |

[Chromium 的资源候选检查](https://chromium.googlesource.com/chromium/src/+/320e043c27115e490236803d38a3bac84239eff5/components/viz/common/resources/transferable_resource.h#167)检查 Scanout 用途位。默认路径已缺少此条件。两项实验开关同时调整也未观测到 NV12 子表面。追踪没有给出实验路径最终拒绝视频提升的具体分支。没有依据在 Tessera 隐藏分数缩放协议或放宽 KMS 条件。

### 控制颜色与可见性

旧片在本机 ffprobe 中只有矩阵标为 BT.709，Chrome 帧显示 SMPTE 170M。改用 FFmpeg setparams 为输入帧指定三项 BT.709 标签，再核对 Chrome 帧。上表使用旧片，修正后复验默认与双开关两端，结论一致。下面只列修正后结果。Chrome 追踪计数取播放开始后第 1 至 4 秒，包含提前解码，不能逐帧相减。

| 全屏 Chrome | VA-API SubmitDecode | NV12 SubmitFrame | 视频 AppendQuads | Skia DrawTextureQuad |
| --- | ---: | ---: | ---: | ---: |
| 默认，可见 | 88 | 86 | 86 | 86 |
| 双开关，可见 | 90 | 84 | 84 | 84 |
| 默认，隐藏 | 88 | 12 | 0 | 0 |

额外独立运行默认参数，不开启协议或 GPU 追踪。先隐藏视频再显示，窗口为 1018×658，全屏为 1280×720。各录制 2 秒，浏览器采样区间独立。时间为 Chrome GPU 进程的 DRM 引擎活动毫秒。

| 模式 | 浏览器采样 ms | 解码帧 | 浏览器丢帧 / 总数 | Video | Render | 桌面提交 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 窗口隐藏 | 2099 | 60 | 0 / 60 | 60.28 | 0.00 | 0 |
| 全屏隐藏 | 2100 | 67 | 0 / 67 | 72.32 | 0.00 | 0 |
| 窗口可见 | 2000 | 60 | 7 / 60 | 49.90 | 34.22 | 55 |
| 全屏可见 | 2000 | 60 | 6 / 60 | 54.14 | 81.42 | 55 |

可见播放引入的纹理绘制与页面合成可解释主要 Render 差异。该对照无法单独计量颜色转换、缩放和混合，也没有为设备建立异常阈值。隐藏视频时浏览器的丢帧数不能代表观看体验。headless 可见样本有丢帧，不能用作物理播放流畅度的结论。抖音登录限制及功耗基线仍未解决。

本机精简记录在 `target/presentation/2026-12-24-chrome-viz/`。flags.jsonl 为旧片四组追踪，new.jsonl 为 BT.709 三组追踪，attachments 统计整个进程的附着。hideFinal、showFinal 为上表无追踪记录。旧片 show1、hide1、hide2、show2 为先前交错对照，show2 全屏 Video 增量为零，不作硬解依据。

## 辅助平面与物理翻页复验（2026-12-24）

同一台机器和下节所述显示模式。调试构建，三轮均已返回 tty1。路径决策见 [ADR-0346](docs/adr/0346-video-plane-visibility-and-commit.md)。本地精简记录在 `target/presentation/2026-12-24-plane-timing/{first,second,third}`，不入库。first 是加追踪后的基线，second 已修复空间判断，两者均早于最后的辅助平面状态修复。

- 第一轮全屏 NV12 在 Chrome 前后都能恢复 Overlay，未复现先前的全屏异常。窗口 NV12 四阶段各 1 秒均为 30 次合成。面板 (622,817,292,143) 与视频 (172,152,320,180) 在逻辑坐标下分离，却记录 90 次面板阻挡。
- 第二轮窗口与全屏 NV12 各阶段 2 秒，依次为 Overlay 60、合成 60、合成 60、Overlay 60。Chrome 窗口与面板相交，仍为合成 62 次，全屏直扫 59 次。浏览器分别丢 0/63（2100 ms）和 0/61（2000 ms）。窗口 Chrome Video / Render 和 Tessera Render 分别为 31.71 / 135.99 / 156.91 ms，全屏为 36.83 / 347.81 / 0 ms。采样区间独立。不能据此把 Chrome Render 判为软件解码，或推断节电。
- 第二轮另一次窗口 NV12 各阶段 1 秒。整个窗口生命周期出现 89 次激活，clear 和 restored 的 Tessera Render 分别为 265.72 和 135.69 ms。混合提交成功后丢弃辅助平面状态，导致重复激活并使 Primary 失效。已修复两条提交路径并通过本地回归。第三轮验证如下。

第三轮在相同显示模式下复测状态修复。按每阶段时长区分，Render 为 Tessera 在 clear 和 restored 两个录制区间内的引擎活动增量。连续翻页数取整段追踪中未伴随 Primary 录制、没有渲染帧样本的最长连续区间，含预热，与固定录制分别计数。

| NV12 场景 | 生命周期激活次数（第二轮 → 第三轮） | clear / restored Overlay 提交 | Render（ms） | 连续翻页 |
| --- | --- | --- | --- | --- |
| 全屏 2 秒 | 136 → 3 | 61 / 60 | 0 / 0 | 67 / 66 |
| 窗口 2 秒 | 149 → 3 | 60 / 60 | 0 / 0 | 67 / 66 |
| 窗口 1 秒 | 89 → 3 | 30 / 30 | 0 / 0 | 37 / 36 |

三次激活分别对应初次显示、控件隐藏、结束时视频子表面解绑后重新挂载。12 段录制均无追踪事件丢失或重试。opaque 和 alpha 都回退合成。结论限定于该合成测试的稳定播放段，切换及窗口动画仍可触发 Primary 重绘。第三轮未重跑 Chrome，未测瓦数。构建使用本机 Optics 0.0.122，结束后恢复原工作区 0.0.121 锁文件，复用启动器前需同步本地依赖并重新构建。

第二轮本地 Chrome 开启客户端协议追踪。依照[测量说明](docs/dev/guides/verification/presentation-scenarios.md)按反馈对象及出现次序匹配，前后时钟偏移仅差 1 µs。取首次带反馈的客户端提交后 0.5 至 8.9 秒内可唯一关联的样本，独立于上述 2 秒录制。下表按毫秒拆分各自最长一次物理翻页间隔。首段从上一次翻页算到客户端记录本次提交请求。晋升包含等待 acquire fence 的时间，晋升到 KMS 包含调度和可能的 GPU 录制提交。

| 路径 | 匹配数 | 最长间隔 | 至客户端请求 | 至服务端提交 | 至晋升 | 至 KMS 调用 | 至内核翻页 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 窗口 | 243 | 75.002 | 58.339 | 0.090 | 2.616 | 1.720 | 12.237 |
| 直扫 | 249 | 66.668 | 59.763 | 0.456 | 4.111 | 0.277 | 2.061 |

两组间隔中位数均为 33.333 ms。窗口 13 次、直扫 14 次间隔至少 50 ms，其中分别有 8 次、14 次在客户端请求时已过 50 ms。不能由此区分解码供帧、浏览器调度及合成器回压，也不能追溯归因旧样本或排除卡顿。真实抖音仍受登录提示阻挡。

## 固定时长复验（2026-12-24，更新下文结论）

在 ab675c4c 加当前工作区修改的 debug 构建上，复用 tty3，测试完成后已切回 tty1。本轮未改合成和分配策略。原 direct-scanout 诊断在 120 Hz 下会被 30 fps 内容的正常刷新间隔提前触发。记录停止后到取回快照的等待曾被计入时长，导致提交速率偏低。旧样本保留路径证据，避免用其计算提交率。现用 pacing 固定时长搭配相同的 scanout、app_frame 采集项，冻结快照的截止时间取实际租期终点。

单屏 eDP-1，3072×1920，120 Hz，2 倍缩放。Chrome 159.0.8154.112-1 播放本地 640×360、30 fps、无音轨 H.264，独立临时配置。以下每行均为 2000 ms 录制。引擎活动单位为 ms，按进程、PCI、DRM client 去重。浏览器列为 getVideoPlaybackQuality 的增量。各列独立采样，不能逐帧相减。

| 场景 | 浏览器丢帧 / 总数 | Chrome Video | Chrome Render | Tessera Render | 桌面提交 |
| --- | --- | --- | --- | --- | --- |
| 窗口播放 | 0 / 59 | 59.52 | 155.45 | 181.06 | 合成 60 |
| 窗口暂停 | 0 / 0 | 0 | 0 | 19.57 | 合成 1 |
| 全屏播放 | 1 / 59 | 46.12 | 332.85 | 0 | 直扫 59 |
| 全屏暂停 | 0 / 0 | 0 | 0 | 0 | 0 |

- 窗口逻辑尺寸 1018×898，全屏 1536×960。窗口播放时 direct 的 visible-shell-pixels (HotZones) 和 overlay 的 client-overlay 各增加 64。暂停时 shell Render 增加 1.58 ms。另一轮全屏暂停受 window-switcher 干扰，拒绝增加 16 次，不作空闲基线。
- 受控 30 fps SHM 窗口按可见、被不透明静态全屏窗口完全覆盖、恢复、暂停各测 2 秒。生产者提交 60、60、61、0 次，桌面提交 60、0、60、0 次。没有持续按 120 Hz 重画的迹象。窗口视频测到最长翻页间隔 123 ms，全屏测到 58 ms，仍须区分提交前延迟、无新帧和提交后等待。
- 全屏父窗口内的 NV12 子层起初 30 次 overlay，显示不透明和半透明控件时分别 36、30 次合成。隐藏控件后 30 次生产者提交对应 58 次合成，client-overlay 拒绝增加 60 次。该计数合并面板和其他覆盖表面，尚不能判定来源或证明回升成功。保留遮挡保护。另一轮 XR24 全屏根表面四阶段均为 30 次提交，路径为 overlay、合成、合成、overlay。
- 单独记录 Wayland 协议时，Chrome 在 Tessera headless 和嵌套 niri 26.04 上各只有一个表面 attach，均为 AB24，未调用 get_subsurface。两者都绑定 fractional scale。[Chromium 主线](https://chromium.googlesource.com/chromium/src/+/refs/heads/main/ui/ozone/platform/wayland/host/wayland_connection.cc) 的 ShouldUseOverlayDelegation 在存在 fractional scale 管理器时关闭委派，且还要求 single pixel buffer。主线未与本机二进制逐版本核验。没有理由隐藏协议或为特定浏览器放宽合成规则。
- 等尺寸 1280×800 的独立对照，顺序 Tessera、niri、niri、Tessera，每段约 4 秒。Chrome GPU Render 依次为 32.87、41.55、41.22、30.45 ms，浏览器丢帧依次为 9/120、5/120、5/119、12/121。niri 嵌套在 Tessera headless 上，后端时序不同，仅用于判断现象是否跨桌面存在。
- [抖音公开视频](https://www.douyin.com/video/7712612554941549858) 弹出登录与外部应用提示，已停止，未使用个人配置。没有取得可归因于目标视频的稳定样本。没有同条件的旧构建功耗基线，未推断节能效果。
- 固定 Tessera headless 120 Hz、1 倍缩放、640×360 H.264 和同一全屏页面，按小、大、大、小各测约 4 秒。1280×800 下 Chrome Render 分别为 40.27、62.64 ms，2560×1600 下为 129.11、111.88 ms。像素量 4 倍，Render 均值约 2.34 倍，Video 均值从 115.21 到 108.46 ms。尺寸影响客户端绘制，无法将差额分解成转换、缩放或网页合成的独立成本。

本机原始记录在 `target/presentation/2026-12-24-attribution/`。initial 前缀保留修复前的记录。固定时长数据见 drm-chrome、drm-occlusion、drm-nv12，浏览器对照见 browser-comparison、browser-size。恢复测试应同时记录阻挡表面的身份与交叠范围，确认发生异常的时段后再决定是否修改策略。

## 测试入口更新（2026-12-24）

按 [验证指南](docs/dev/guides/verification/presentation-scenarios.md) 构建后，从 `target/debug/tessera-presentation test` 开始。默认场景使用私有 headless 桌面与 SHM。完整矩阵用 `test --matrix --card /dev/dri/card1`，先核对设备节点。Chrome 和 mpv 用同一程序的 `chrome` 和 `mpv` 子命令。旧 Python 入口已移除。报告已统一为 JSON Lines v2，字段迁移和职责见 [ADR-0345](docs/adr/0345-presentation-test-runtime.md) 与验证指南。

本轮 headless 矩阵 16 组共 64 个阶段通过，另有 Chrome 4 条、mpv 2 条和 P010 基准 4 条记录，均无事件丢失或重采样。本机结果在 `target/presentation/2026-12-24-native/`。下文的物理 DRM 数据来自先前 tty3 会话。本轮没有切换 VT，尚未在物理输出复测新运行器。

## 续接实测（2026-12-24，以下结果更新原文 P0 状态）

同一对工作区 HEAD 与本地改动。通过启动器 debug 联合预构建，在已登录的 tty3 启动独立 DRM 会话，测试后已退出并返回 tty1。只读核对 eDP-1 使用 3072×1920、120 Hz、2 倍缩放。4 个辅助平面中，2 个支持 NV12/P010，固定 zpos 1、2，低于 Primary 的为 0。

Flatpak Chrome 159.0.8154.112-1 原生 Wayland，每组新建临时配置，唯一窗口。播放本地 testsrc2 H.264 640×360、30 fps、静音，页面黑底、无控件，5 秒后暂停。窗口为 1018×898 逻辑像素，浏览器 kiosk 全屏为 1536×960。四次均记录 VaapiVideoDecoder 初始化、解码帧数增长及 GPU 子进程 Video 时间增长，暂停后 Chrome 两项增量均为 0。未另取 media-internals。下表引擎时间单位为 ms，两个端点按 PCI 和 DRM client 去重。

| 条件 | 诊断 ms | fdinfo ms | Chrome Video | Chrome Render | Tessera Render | shell Render | 提交 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| 窗口 1 | 1252 | 1280 | 19.313 | 95.316 | 108.667 | 0.452 | 合成 31 |
| 全屏 1 | 1251 | 1297 | 19.951 | 182.986 | 0 | 0 | 直扫 28 |
| 窗口 2 | 1251 | 1278 | 23.387 | 98.605 | 97.007 | 0 | 合成 30 |
| 全屏 2 | 1251 | 1299 | 13.888 | 229.905 | 0 | 0 | 直扫 31 |

所有输入观测均为单一 root AB24，modifier 0x10000000000000f，无独立视频子层。窗口两次 direct 的 visible-shell-pixels (HotZones) 各增加 48，第二次 overlay 的 client-overlay 增加 48。全屏两次拒绝无增量。全屏直扫的是 Chrome 已绘制的 RGB 整页。不能把 Chrome Render 全归因于某个绘制步骤，也没有依据放宽 YUV 策略。窗口 2 仅 29 次输入观测，不能与提交逐帧配对。

八个样本均无事件丢失或重试。四次播放均因多刷新周期间隔提前触发，最长间隔依次为 66、74、58、66 ms。暂停第一组仅一次合成，Tessera Render 2.354 ms、shell 0.156 ms，间隔 707 ms。其余暂停样本均无提交且三进程引擎增量为 0。已修订 ADR-0343 和诊断描述。长间隔需结合客户端是否有新帧判读，尚未排除卡顿。未测功耗、旧构建同条件基线、抖音、字幕、遮挡和录屏回退。

复跑用 `target/debug/tessera-presentation chrome`（headless）。已有空闲隔离 DRM 桌面时，追加 `--socket "$sock" --display "$WAYLAND_DISPLAY"`，两者须指向同一测试会话。运行器不会切换 VT。物理实验用临时采集脚本完成，整理后的仓库脚本在 headless 复测。恢复交接锁文件后重新预构建需先运行 `cargo metadata --offline --format-version 1 >/dev/null`，再按下文启动器命令加 `--profile debug`，结束后核对并恢复仅本地版本差异。

---

以下为首次交接时的记录。

## 1. 接手目标与进度

用户最初观察到 Chrome 播放抖音时 Chrome 和 Tessera 都有 GPU Render 消耗，希望找出异常原因，并从关注点分离、集中封装和长期维护角度治理分散的呈现逻辑。用户允许必要的破坏性架构调整，要求每项决策有证据、遵循 KISS、更新 ADR，并落实代码和验证。

**优先做物理 DRM 会话下的 Chrome 对照实验。** 两仓已有未提交实现，已通过本地联合构建、自动化测试和 mpv 隔离实验。仍未确认 Chrome 对目标视频是否硬解、向 Wayland 提交什么、能否提升到硬件平面，以及改动是否节能。尚未部署、发布、重启用户桌面或提交 Git。不要把前一轮的推断当作验收结果。

### 工作区

| 仓库 | 路径 | 交接时 HEAD |
| --- | --- | --- |
| Tessera | `/data/projects/tessera-local` | `ab675c4c`，0.0.134 |
| Optics | `/data/projects/optics`，即 `../optics` | `2857432d`，0.0.122 |

**仅拉取 HEAD 会丢失本次实现。** 两个工作区及未跟踪文件都必须保留。Tessera 原本就有大量用户修改，包括 avatar、scene、settings、shell、lock、Cargo.toml、Cargo.lock 和文档。不要整仓回滚、清理或全部暂存。Optics 开工前工作区干净。先读 `../optics/AGENTS.md`，其中禁止使用 git stash、branch、reset，命令需要有界。先执行以下只读检查。

```bash
pwd
git status --short
git -C ../optics status --short
git diff --stat
git -C ../optics diff --stat
cat ../optics/AGENTS.md
cat .cargo/config.toml
```

以下三个新增文件在交接时尚未跟踪，普通 git diff 不包含它们。

- [Tessera ADR-0343](docs/adr/0343-video-plane-assignment.md)
- Optics ADR-0214 位于 `../optics/docs/adr/0214-video-sample-representation.md`
- [隔离视频对照指南](docs/dev/guides/verification/presentation-scenarios.md)

## 2. 已知事实和证据边界

- 现场为 Intel Arrow Lake-P、i915、eDP-1、3072×1920、120 Hz、缩放 2。Chrome 为 Flatpak 原生 Wayland。旧 PID 不可复用。
- 现场只读查询曾发现 Primary 固定 zpos=0，两个支持 NV12 的 Overlay 固定在 1、2。因此现有要求低于 Primary 的 Underlay 无法在该输出工作。Overlay 格式支持仍需结合 modifier、颜色、裁剪、缩放、同步和完整的 atomic TEST_ONLY 验证。重新查询当前硬件状态，勿硬编码 plane ID。
- 旧桌面一次 256 帧窗口中 235 帧标为 Composited、21 帧为 Cursor Only。旧代码可能漏记辅助平面单独提交。该窗口无可靠播放状态关联，不能用作 Chrome 性能基线。
- 旧 Chrome GPU 进程曾有独立 Render 和 Video DRM client。短时采样 Video 没增长，累计时间只能证明历史活动。硬件解码、DMA-BUF 共享、浏览器图层合成、桌面合成和显示扫描是独立阶段。Chrome Viz 可能在硬解后处理网页、控件及视频颜色转换。Tessera 无法从已合成的 RGB 缓冲区还原独立视频层。
- 纠正先前判断。旧 Optics 已有根据 RGB primaries 推断 BT.709/BT.2020 的分支，缺口是显式矩阵、量化范围和 P010 精度。旧实现不是固定只支持 BT.709。

### 已复现的实验

新编译的 Tessera headless 会话，mpv 播放同一段本地生成的静音 H.264 测试视频，640×360、30 fps。两次都由 mpv 日志确认 VA-API 硬解。下表为最后一次运行，计数来自 i915 fdinfo 增量，单位为引擎毫秒。

| mpv 输出 | 窗口输入 | 采样 ms | 播放器 Video | 播放器 Render | Tessera Render | 提交 |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| dmabuf-wayland | child NV12 | 2013.5 | 31.003 | 0 | 63.018 | 69 |
| gpu-next / Vulkan | root AB30 | 2018.7 | 55.349 | 44.870 | 48.597 | 72 |

两组均为合成提交，诊断事件丢失为零。这个实验表明相同解码方式可产生不同客户端渲染负载。引擎时间随频率、场景和采样窗口波动，单次结果不能量化优化收益。headless 无物理 KMS，mpv 也不能代替 Chrome。脚本只统计两个采样端点都存在的 DRM client，未计独立 shell 进程，缺失计数不能按零处理。

## 3. 实现地图和长期约束

| 职责 | 主要入口 | 已落实的规则 |
| --- | --- | --- |
| Wayland 与数据模型 | `crates/tessera-wayland/src/{state.rs,lib.rs,server/window_manager.rs}`、`crates/tessera-primitives/src/geometry.rs` | 保留视频矩阵及范围到关闭动画。客户端绘制顺序来自 Wayland 树 |
| 场景事实 | `crates/tessera/src/runtime/{damage,scanout}.rs` | 混合 SHM 与 DMA-BUF 的最终绘制位置、按输出过滤遮挡、软件光标相交、候选和 acquire fence |
| 纯策略 | `crates/tessera-composite/src/presentation/{plan,scanout,overlay,underlay}.rs` | 共用 SceneBlocker、OutputPlaneAssignment、PerOutputPlaneState。删除重复 AuxPlaneState。切换 surface 要重绘，同一 surface 换 buffer 可保留 Primary |
| 绘制与执行 | `crates/tessera-composite/src/lib.rs`、`crates/tessera/src/runtime/{commands,rendering}.rs`、`presentation/bypass.rs` | 只排除获选 surface。保留父页面、兄弟层和阴影。未就绪 fence 仅阻断当前候选，避免记成永久 KMS 拒绝 |
| DRM | `crates/tessera-platform/src/drm/{planes,device,multi_gpu}.rs`、`device/overlay.rs` | 主卡与副卡共用 Primary 验证，探测及导入选择同一块满足全部条件的辅助平面。内核验证仍为最终依据 |
| Optics | `../optics/libs/gfx/include/optics/gfx/core.h`、`libs/gfx/src/canvas/{image.c,canvas.c,shaders/canvas_image.frag.slang}`、`crates/optics-gfx/src/image.rs` | 可选 YCbCr descriptor，显式矩阵与范围独立于 RGB 色域。缺省保持旧行为。NV12/P010 先还原码值再做颜色变换 |
| 可观测性 | `crates/tessera-telemetry/src/{event,analyze}.rs`、`crates/tessera/src/runtime/event_loop.rs`、`crates/tessera-{protocol,control}` | 输入观测、提交路径、硬件库存和累计拒绝历史分开。修复 overlay-only 成功后漏记路径 |

已修订 ADR-0235、0236、0314 及两仓索引。阅读 ADR-0343 后再改策略。保留现有统一规划器，避免再建并行状态机。禁止用浏览器名或更新频率猜测视频层。不要把窗口策略下沉到 Optics。

现有新路径很保守。仅当全局最后一个客户端绘制为所属窗口的 YUV 子层、完全不透明、位于窗口和输出内、映射可表达、整数缩放、无冲突遮挡、颜色可匹配且硬件允许时，才考虑上层 Overlay。任何更高绘制、主屏可见 shell 像素等都可能使其失效。全局最后绘制限制可能误伤其他输出，这是后续需要实测的优化点。当前每输出最多一个辅助层。多层透明 UI 加视频的方案暂缓，重新采纳前必须证明混合、带宽、回滚、释放 fence 及截图正确性。

## 4. 复现与回归

本地 `.cargo/config.toml` 将 Optics 指向兄弟仓库并动态链接。正式构建固定 Optics 0.0.124 的提交 `9f05ee8e`。更新后应一起重建合成器和 shell，避免混用不同版本的动态库。不要把本地路径锁文件带入正式提交。

```bash
# 已配置 Meson build 目录时
(cd ../optics && meson compile -C build -j 6 && meson test -C build -j 6)
(cd ../optics && ./tools/format.sh --check && cargo fmt -p optics-gfx -- --check)
(cd ../optics && cargo test -p optics-gfx --lib)
cargo build -p tessera -p tessera-shell-client -p tessera-settings -p tessera-tests --bins
target/debug/tessera-presentation mpv
cargo test -p tessera-composite -p tessera-wayland -p tessera-platform \
  -p tessera-telemetry -p tessera-control -p tessera-protocol \
  -p tessera-primitives -p tessera --lib --bins --no-fail-fast
cargo test -p tessera-tests --test integration
cargo clippy -p tessera -p tessera-composite -p tessera-control \
  -p tessera-telemetry -p tessera-platform -p tessera-protocol \
  -p tessera-primitives -p tessera-wayland --lib --bins --tests --no-deps -- -D warnings
cargo xtask check-adrs
cargo xtask check-docs
```

脚本要求 Linux、dbus-run-session、带 libx264 的 ffmpeg、支持 VA-API 和两种输出的 mpv。Optics 的 shader_cross_targets 需要 dxc 在 PATH，必要时将其 lib 目录加入 LD_LIBRARY_PATH。上次使用经 SHA-256 校验的 Microsoft DXC 临时安装，不能假定仍在环境里。勿关闭门禁来取得通过结果。

| 已运行检查 | 交接时结果 |
| --- | --- |
| Tessera 八个包的 lib/bins | 1138 通过，9 忽略 |
| Tessera integration | 194 通过 |
| Optics Meson | 249 通过，2 跳过，0 失败。跳过普通 DMA-BUF 导入和 validation layer |
| Optics GPU YCbCr 回读 | 140/140 检查通过，覆盖 2 格式 × 3 矩阵 × 2 范围及非法描述符 |
| Optics Rust | 16 通过 |
| Clippy、格式、ADR、文档、隔离会话 | 通过 |

本机临时记录可查 `/tmp/ts343latest`、`/tmp/ts343integration`、`/tmp/ts343lint2`、`/tmp/op343final`、`/tmp/op343rust`。日志会过期，优先重新执行测试。未声称整个 workspace、全部 E2E 或物理 DRM 已通过。

## 5. 优先执行的下一步

### P0 — 确认运行的是新版本并验证 Chrome

1. 阅读 [本地验证说明](docs/dev/guides/local-verification.md)。先预构建，使用空闲 VT 启动隔离的 DRM 会话。不要退出用户正在使用的桌面。以下 tty3 为示例，需改为实际空闲 VT。没有空闲 VT 或会影响用户工作时，先说明并协调切换。
2. 使用同一构建目录及对应 IPC。此前调试版 CLI 连接旧系统会话被 `tessera-owner-admin` 拒绝，属于进程权限隔离。不要绕过鉴权。
3. 在隔离会话内启动测试浏览器，确认没有把请求转交旧 Chrome 实例。记录浏览器版本、Wayland 后端、codec、分辨率、帧率、显示模式和缩放。用 `chrome://media-internals` 确认当前播放器解码器，`chrome://gpu` 仅表示能力。

```bash
./scripts/run-drm-session.sh --instance tty3 --build-only
# 在选定的空闲 VT 执行以下启动命令
./scripts/run-drm-session.sh --instance tty3 --no-build
# 在另一个终端查询这次会话
bin=$(./scripts/run-drm-session.sh --instance tty3 --print-bin-dir)
sock=$(./scripts/run-drm-session.sh --instance tty3 --print-ipc)
"$bin/tessera" --socket "$sock" -j system frame-stats
"$bin/tessera" --socket "$sock" -j window list
"$bin/tessera" --socket "$sock" -j diagnose direct-scanout --duration 5
```

4. 固定同一片源、显示模式和电源状态，分别测暂停、窗口播放、全屏无控件、控件或字幕出现、遮挡和录屏。每个条件重复多次。受控本地视频与抖音分别记录。同步读取 Chrome GPU 子进程、Tessera 和 shell 的 `/proc/<pid>/fdinfo`，按 PCI 设备与 DRM client ID 去重。用引擎计时增量除以实际采样时间，注明多引擎容量。测功耗须另取能耗计数，不用 Render 时间替代功耗。
5. 记录 `frame.plane_inventory`、`frame.plane_rejections` 的前后差值、`dmabuf_inputs`、`submitted_by_path`、`dropped_events` 和帧时间。诊断可能提前触发，使用返回的实际时长。窗口 ID 可与窗口列表关联，slot 只在当帧有效。输入观测可能重复，提交路径是整帧摘要，多输出时不等于某窗口成功上屏。必要时补充按输出关联的候选、拒绝及实际提交事件，避免暴露指针、PID、网页标题或 URL。

### P1 — 根据证据决定代码改动

- 只有 RGB 根表面时，先核对浏览器提交方式。不要为不可见的视频子层放宽安全条件。
- 出现 NV12/P010 子层时，逐项检查最终绘制顺序、显式颜色属性、裁剪、比例、shell、光标、fence、modifier 和 KMS 实际拒绝。优先定位阻断条件再优化。确认 TEST_ONLY、真实提交和 overlay-only 连续更新都成功。
- 用字幕、透明控件、窗口关闭、同位置切换子层、截图、录屏、多屏弹窗和强制拒绝测试回退。确认没有漏画、阴影消失、花屏、旧帧、颜色跳变或录屏缺失。对照合成与硬件路径的颜色。
- 复核是否应将全局最后绘制约束缩小到输出或候选区域，只有能证明绘制顺序、遮挡和 backdrop 采样范围时才放宽。保持策略在 composite，硬件能力在 platform，执行在 runtime。

### P2 — 正式依赖与发布

1. Optics 0.0.124 已提供显式 YCbCr 接口。Tessera 对 NV12 和 P010 直接传递矩阵与量化范围。
2. 在无本地 patch 的环境中验证静态链接、测试和实际运行。
3. 交付时列出两仓版本、复现条件、前后数据、失败与未测项。需要用户授权的发布、推送或桌面切换单独处理。

**完成标准**：能说明目标 Chrome 视频如何解码、交给 Tessera 的缓冲区类型和实际呈现路径；能解释各端 Render 来源，并给出具体阻断证据或直出成功证据；所有正确性和回退测试通过；任何节能或性能结论都有同条件对照。无法取得物理会话时，明确保留未验证项。
