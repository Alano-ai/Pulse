# Pulse

[![Windows](https://github.com/Alano-ai/Pulse/actions/workflows/windows.yml/badge.svg)](https://github.com/Alano-ai/Pulse/actions/workflows/windows.yml) [![License](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)

Monitor local AI sessions, CPU, memory and multiple GPUs on Windows. One small Rust executable includes the dashboard, a [JSON API](docs/API.md) and a Prometheus exporter.

Windows x64 本地对话与资源监控器。一个 Rust 可执行文件，内置原生 HTML、CSS 和 JavaScript 看板，无第三方 Rust 包。运行时不需要安装 Rust、Node.js 或 .NET。

[本机 API](docs/API.md) · [OpenAPI](docs/openapi.json) · [PowerShell 读卡示例](examples/Gpus.ps1) · [Prometheus 配置](examples/prometheus.yml) · [参与开发](CONTRIBUTING.md)

## 使用

双击 `Pulse.exe` 打开 [本机看板](http://127.0.0.1:49731/)。连续约 3 分钟没有看板或数据请求时，采集器自动退出。再次双击会复用已有看板。需要切换启动参数时先让旧实例退出。

- 点击任一显卡卡片，切换下方对话、进程、资源分布和历史曲线的统计设备。顶部「GPU / 显存」切换各卡的趋势指标。
- 选择「有进程」，点击显存列排序。进入对话详情可同时比较所有显卡的利用率、专用显存、共享显存。
- 点击「进程明细」搜索名称或 PID。按 `/` 聚焦搜索，按 `Esc` 关闭详情。暂停只冻结页面，再次恢复时补齐采样数据。
- 峰值和趋势仅保留最近 10 分钟。每秒采样一次，短于采样间隔的进程可能没有记录。若驱动缺少计数器，或没有能明确归属的进程，显示「—」。
- 在「监控说明」中下载最新 JSON 快照，或复制本机查询命令。快照省略真实会话 ID、标题、路径和进程名，仍含设备型号、PCI 地址和活动信息。

## 接入脚本与监控系统

看板启动后，在本机 PowerShell 执行以下命令。

```powershell
$base = 'http://127.0.0.1:49731'
$frame = Invoke-RestMethod "$base/api/v1/snapshot" -Headers @{'X-Pulse'='1'}
$frame.gpus | Format-Table name, pci, utilization_percent, power_watts
$frame.sessions | Where-Object status -eq 'running'
curl.exe --fail "$base/metrics"
```

| GET 路径 | 内容 |
| --- | --- |
| `/api/v1/snapshot` | 同一采样时刻的主机、显卡和对话 |
| `/api/v1/gpus` | 每个逻辑适配器的容量、用量、温度和功耗 |
| `/api/v1/sessions` | 主对话代号、状态、活跃子代理数、匹配进程数和各卡负载 |
| `/metrics` | Prometheus 指标，只按显卡或状态分组 |
| `/health` | 检查看板或导出服务是否在线 |

JSON 使用字节、毫秒及 0–100 的百分比，缺失读数为 `null`。Prometheus 利用率用 0–1 的比值，缺失值不生成指标。若 `provider_ok` 为假，对话索引或历史不可用，对话可能为空或来自缓存。主机和显卡仍独立采样。

只做采集时用 `.\Pulse.exe --export-only`。这个模式持续运行，关闭网页和内部接口，跳过标题、工作目录及项目查询，不保存十分钟趋势。设置 `PULSE_EXPORT_TOKEN` 后，JSON 和指标均要求 Bearer 令牌。配置令牌时必须指定 `--export-only`，否则新进程退出。请参阅[令牌示例和数据约定](docs/API.md)。两种模式占用同一个本机端口。

## 内存与精度

| 启动方式 | 工作集 | 专用内存 | 指标 |
| --- | ---: | ---: | --- |
| 双击或 `Pulse.exe` | 约 41 MiB | 约 27 MiB | Windows 计数器和 NVIDIA 驱动数据，优先用于 CUDA 任务 |
| `Pulse.exe --export-only --lite` | 约 19 MiB | 约 7–8 MiB | 仅接口，使用 Windows 计数器，缺少温度、功耗和部分 CUDA 负载 |

这些是双显卡电脑上的短时采样，仅含采集器进程。实际占用取决于驱动、进程数、会话数等。工作集和专用内存是两个不同口径，不要相加。浏览器另占内存。两个参数可独立使用。

可在程序所在目录用 PowerShell 启动精简模式。

```powershell
.\Pulse.exe --lite
```

## 如何读数

**多显卡**　DXGI 枚举硬件，通过适配器 LUID 关联 Windows 性能计数器。应用首次按专用显存容量排序，编号可能与任务管理器不同。正常每 20 秒重新检查硬件列表，扫描失败约 3 秒后重试。只有 PCI 地址在双方唯一且硬件 ID 匹配时才采用 NVIDIA 驱动传感器。驱动地址缺失或冲突时保留 Windows 计数器。设备历史按 ID 隔离，同一台机器重启或重新接入后 ID 可能变化。

| 设备情况 | 看板表现 |
| --- | --- |
| 无可用显卡 | 隐藏 GPU 列，资源分布切换到内存 |
| 1–2 张卡 | 每卡独立曲线，可切换表格统计对象 |
| 3 张及以上 | 同时显示全部卡的读数与进度条，选中卡显示大曲线 |
| 同型号多卡 | 通过 PCI 地址或可区分的短 ID 标注 |
| 驱动报告多张物理卡共享一个逻辑适配器 | 只列逻辑设备和容量，标注 `partial=true`，避免把某个物理节点的读数当作整组用量 |

**显存**　有少量专用内存、以系统内存为主的设备优先展示共享用量，判断条件是专用容量不超过 512 MiB 且存在共享额度。共享额度属于系统内存，不能和 RAM 再次相加。详情同时列出两种内存。默认模式优先通过 NVML v2 区分已分配、驱动预留与空闲显存。只支持旧接口的驱动可能把预留计入已用。

**利用率**　进程 GPU 取最忙引擎与可用驱动计算采样中的较高读数，多进程取峰值。整卡读数独立采集，采样窗口可能不同。个别驱动不提供进程级 CUDA 利用率，无法从整卡数据推算每个对话的占比。CPU 按全机逻辑处理器总量归一化。内存取进程工作集，可能含共享页，分布图为估算。I/O 为读写字节速率。

**工作状态**　读取本机未归档对话的最近一轮，活动文字表示最近记录的事件。活跃子代理并入主对话，已结束的回合仍可能留下后台进程。超过 15 分钟无更新的运行中回合会标记「无更新」。云端推理资源不在本机指标内。

## 名称与适配

页面默认名为 Pulse。通过启动进程的 `PULSE_NAME` 环境变量修改页头与浏览器标题，无需改代码。不会改写真实对话标题、进程名或文件路径。

```powershell
$env:PULSE_NAME = 'Orbit'
.\Pulse.exe
```

当前实现提供一个本机桌面会话适配器。更名不会自动接入另一个工具。后续可在 `src/provider.rs` 中调整进程标识、工具宿主范围、会话索引和主子线程映射。界面通过统一的会话字段和设备数据展示结果。进程匹配按当前适配器的 UUID 规则验证，接入其他格式需要同时调整验证逻辑。

## 本机权限与隐私

会话库以只读模式访问，仅查元数据，不查消息正文或命令内容。匹配进程时只在当前桌面、当前用户的受支持直属工具宿主中检查已知会话标记。环境块暂存在内存中，使用后清零，不返回其他变量。设置 `PULSE_DISABLE_TAGS=1` 后启动可关闭标签匹配。未匹配的共享服务保留在单独的分组。

服务只绑定 IPv4 回环地址，拒绝跨源数据请求。`X-Pulse: 1` 是请求标记，不能作为身份凭证。默认看板的内部接口 `/api/live` 包含标题、目录和进程名等本机元数据，同机程序仍可读取。请勿转发端口。建议共享机器使用带令牌的纯导出模式。程序没有外部上传、开机自启或写入会话库的功能。详见[隐私范围](SECURITY.md)。

## 编译与检查

在 Windows x64 上使用 Rust MSVC 稳定工具链、Visual Studio C++ 构建工具、Windows SDK 和 PowerShell 7.2 或更高版本。建议在 Developer PowerShell 中构建，确保 `rc.exe` 可用。项目不依赖第三方 Rust 包，构建脚本使用 PowerShell 的 Brotli 功能压缩界面资源。本机验证版本为 Rust 1.100.1。

```powershell
cargo test --locked --offline
cargo build --release --locked --offline
.\target\release\Pulse.exe
```

在正在运行的实例上用 PowerShell 7 做只读检查。根据机器上的物理显卡数量调整参数。

```powershell
.\tests\Check.ps1 -MinimumCards 2
```

`--serve` 启动看板服务但不打开浏览器，`--preview` 使用测试端口 49732。默认端口为 49731。如果端口被占用，启动前可用环境变量 `PULSE_PORT` 指定 1024–65535 范围内的可用端口。服务始终只监听 127.0.0.1。完整检查需要 Node.js 和 PowerShell 7.4 以上版本。

```powershell
node --test tests/ui.test.cjs
.\tests\Release.ps1
```

## 许可证

本项目采用 [Apache License 2.0](LICENSE)。
