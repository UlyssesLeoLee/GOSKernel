# gos-vm

直接启动 GOS 的宿主机程序。它使用操作系统自带的虚拟化接口，不需要 QEMU、OVMF 或磁盘镜像。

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

单击窗口捕获鼠标，按**右 Ctrl** 释放。COM1 日志输出到终端。其余选项见 `--help`。

## 测试

```
cargo test
```

设置 `GOS_TEST_KERNEL=<内核 ELF>` 会额外用真实内核测试加载器。无窗口冒烟测试：

```
cargo run --release -- --headless --until "LOOP #60 " --timeout 120
```

## 限制

- 单 vCPU；没有网卡、磁盘和 virtio-gpu，内核会当作设备不存在。因此配色不会存盘。
- COM2、COM3 默认不开放。需要 k-chat 或 `gos-vk-viewer` 时加 `--com2 127.0.0.1:14444` 或 `--com3 127.0.0.1:14445`。
- 不支持字符串端口指令（`rep insb` 等），遇到时会报错退出。内核目前没有使用。

## 结构

`loader` 解析 ELF、建页表并填写 `BootInfo`；`machine` 把端口访问分发给 `pic`、`pit`、`ps2`、`uart`、`video`；`hv/whpx` 与 `hv/kvm` 是两个后端；`vm` 是运行循环；`gui` 是窗口。设备模型不依赖平台，两个后端共用。
