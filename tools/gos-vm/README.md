# gos-vm

直接启动 GOS 的宿主机程序。它使用操作系统自带的虚拟化接口，不需要 QEMU、OVMF 或预先制作的磁盘镜像。

| 平台 | 接口 | 状态 |
|---|---|---|
| Windows x86_64 | Windows Hypervisor Platform | 已实现；是否实机验证过见 `plan/OPTIMIZATION_PLAN_2026-12.md` 阶段 V |
| Linux x86_64 | KVM | 已实现；CI 用它启动真实内核（`.github/workflows/gos-vm.yml`） |
| macOS、ARM 主机 | — | 未支持 |

## Windows 准备（只需一次）

在 BIOS/UEFI 中开启 CPU 虚拟化，然后用管理员 PowerShell 执行并重启：

```powershell
Enable-WindowsOptionalFeature -Online -FeatureName HypervisorPlatform -All
```

## 构建与运行

在仓库根目录构建内核：

```
cargo build -p gos-kernel --release
```

然后进入本目录运行，会自动找到上一步的内核：

```
cd tools/gos-vm
cargo run --release
```

打包成单个可执行文件（PowerShell）：

```powershell
$env:GOS_KERNEL_ELF = "../../target/x86_64-gos-kernel/release/gos-kernel"
cargo build --release
```

在 Windows 上双击 exe 只出现 GOS 窗口，没有终端窗口。单击窗口捕获鼠标，按**右 Ctrl** 释放。其余选项见 `--help`。

启动后是全屏的 3D 图桌面；按 `Ctrl+E` 打开或关闭带面板的引擎模式。

## 磁盘与日志

窗口模式把文件保存在用户目录里，首次启动自动创建 12 MB 的 `disk.img`：

| 平台 | 目录 |
|---|---|
| Windows | `%LOCALAPPDATA%\GOS` |
| Linux | `~/.local/share/gos` |

同一目录下的 `boot.log` 是最近一次启动的 COM1 日志。`--disk FILE` 换一个磁盘，`--no-disk` 不用磁盘；`--headless` 默认不用磁盘。已有的文件从不格式化。备份就是在 GOS 关机后复制 `disk.img`。

## 运行 Linux 和 Windows 程序

把程序放进上述目录里的 `apps` 文件夹，或直接拖到 GOS 窗口上。然后在桌面点 `Programs` 选择，或按回车输入 `run 程序名 参数`。``Ctrl+` `` 在程序窗口与桌面之间切换。GOS 对这个文件夹只读；程序自己写的文件存在 GOS 的磁盘里。

`--apps DIR` 换一个文件夹，`--run "程序 参数"` 启动后立即运行，例如：

```
cargo run --release -- --headless --apps DIR --run "hello.exe one" --until "[exit 0]" --timeout 60
```

程序结束时串口输出 `[exit 退出码]`；退出码不符时，上面的命令会超时并报错。

能运行哪些程序见 [ADR-022](../../doc/03_详细设计/ADR-022-compat-nodes.md)。

## 测试

```
cargo test
```

设置 `GOS_TEST_KERNEL=<内核 ELF>` 会额外用真实内核测试加载器。无窗口冒烟测试：

```
cargo run --release -- --headless --until "LOOP #60 " --timeout 120
```

## 限制

- 单 vCPU；没有网卡和 virtio-gpu，内核会当作设备不存在。
- COM2、COM3 默认不开放。需要 k-chat 或 `gos-vk-viewer` 时加 `--com2 127.0.0.1:14444` 或 `--com3 127.0.0.1:14445`。
- 不支持字符串端口指令（`rep insb` 等），遇到时会报错退出。内核目前没有使用。

## 结构

`loader` 解析 ELF、建页表并填写 `BootInfo`；`machine` 把端口访问分发给 `pic`、`pit`、`ps2`、`uart`、`video`、`disk`、`rtc`、`share`（程序文件夹）；`hv/whpx` 与 `hv/kvm` 是两个后端；`vm` 是运行循环；`gui` 是窗口。设备模型不依赖平台，两个后端共用。
