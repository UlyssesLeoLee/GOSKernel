# Process Scheduler Spec — 让 fork 出来的子进程真正可调度

> 状态：提案，待实现 · 日期：2026-08-14 · 配套：[ADR-019](../../doc/03_详细设计/ADR-019-posix-process-graph-native-semantics.md)（§五、§二）、[Phase 1 spec](2026-08-13-phase1-first-real-process-spec.md)（F 步骤：`fork_module_domain` 已经能给一个 `Running` 模块的子进程建一个真实 CoW 克隆域，但子进程停在 `ModuleLifecycle::Mapped`，从未被调度进去执行——这份规格补上"调度"这一半）

## 目标

`fork_process` 今天做完两件事：图层克隆能力边（`fork_process`）、给子进程建一个真实的、CoW 共享内容的隔离域（`fork_module_domain`，Phase 1 步骤 F）。子进程的内存是真的，但它从未真正运行过一条指令——`ModuleLifecycle::Mapped` 就是终态,没有任何机制能把它变成 `Running`。这份规格要做到：**一个 ring3 进程发出 `fork()` 系统调用后，子进程能拿到父进程发起调用那一刻的完整寄存器现场（包括父进程的整个调用栈内容,因为栈内容本来就随 CoW 内存一起被克隆了),从那个现场真正继续往下跑,而不是从头执行模块入口。**

## 范围边界（明确写在最前面,避免范围蔓延）

**做**：父进程在 ring3 发出 `fork()`，捕获它此刻的完整寄存器现场（`rip`/`rsp`/`rflags`/全部通用寄存器），克隆出的子进程能从这个现场恢复执行——这是"子进程真的是父进程的一个副本，从 fork 调用点分叉"这个 POSIX 语义的核心，不是"子进程重新跑一遍 `entry_offset`"的简化版。

**不做**（本规格之后的独立工作，不在这次范围内）：
- **真正的并发/抢占式多任务**——父子进程"同时"在跑，靠定时器抢占互相切换。今天 ring3 模块的执行模型是"内核发起一次同步阻塞调用进 ring3，等模块自己返回（`ModuleReturn`）才回到内核"，这次规格延续这个模型：子进程被显式触发调度时，同样是内核阻塞式地进入子进程的现场，跑到它自己下一次让出/返回为止，再回到调用者。父子进程不会真的同时执行,是严格串行的——这更接近历史上 `vfork()` 的语义（子进程运行期间父进程停着),不是完整 `fork()` 并发语义。真正的抢占式调度器（定时器中断驱动、就绪队列、时间片轮转多个 ring3 进程）是这份工作打下的地基之上、明显更大的下一步,单独立项。
- SMP / 多核。
- `wait()`/`waitpid()` 之类的父子同步原语。
- `execve()`（替换一个进程的镜像）。
- 向子进程投递信号。

## 背景：为什么"调度"比听起来大

调查 `enter_loaded_module`/`ring3_enter_domain`/`ring3_probe::enter_ring3` 现有实现后确认三个此前没写出来的真实缺口：

1. **`enter_ring3`（[gos-kernel/src/ring3_probe.rs:185](../../crates/gos-kernel/src/ring3_probe.rs:185)）只会"从头开始"**：签名是 `enter_ring3(user_rip, user_rsp, user_cs, user_ss)`——除了这四个之外的所有通用寄存器,构造 `iretq` 帧时全部是未初始化/零值。这对"启动一个模块的入口点"是对的（模块的 `main` 本来就不关心初始寄存器状态),但"恢复一个被 fork 捕获的现场"必须连全部通用寄存器一起恢复,否则子进程读到的就是垃圾。

2. **`syscall` 路径完全不经过 `TrapFrame`**：`k-idt::gos_trap_normalizer` 处理的所有异常/中断都会把完整寄存器现场压成一个 `TrapFrame`（[gos-protocol/src/trap.rs:158](../../crates/gos-protocol/src/trap.rs:158),15 个通用寄存器 + rip/cs/rflags/rsp/ss,现成的"进程现场"结构)。但 `ring3::syscall_entry`（[ring3.rs:126](../../crates/gos-kernel/src/ring3.rs:126)）是完全独立的一条路——`syscall` 指令本身不经过 IDT,trampoline 自己手工 shuffle 寄存器给 `rust_syscall_handler`,从来没有构造过一个完整现场。`fork()` 作为一次系统调用,必须让内核在这次调用的入口点拿到父进程"此刻"的完整现场——这个能力今天不存在,需要新建。

3. **`TSS.privilege_stack_table[0]`（RSP0）从未被设置**——`k-gdt` 只配置了 4 个 IST 槽位（#DF/#PF/#GP/#SS,[k-gdt/src/lib.rs:114](../../crates/k-gdt/src/lib.rs:114)),常规可屏蔽中断（PIT 定时器、键盘……)的门描述符没有 IST 索引,CPL3→CPL0 切换时 CPU 会去读 RSP0——今天是 0。这在"ring3 模块只在关中断的探针里跑一下就回来"的现状下不会暴露（`ring3_probe.rs` 自己的文档注释已经明确记录了这一点),但一旦子进程要在开中断的状态下真正运行（这是"可调度"的前提——不开中断,内核自己都没法在子进程运行期间做任何事),第一个定时器中断打进来就是用 RSP0=0 去建中断帧,是真实的、会当场炸的 bug,必须在开中断跑任何 ring3 代码之前修好。

## 设计

### A. 补上 `TSS.privilege_stack_table[0]`（RSP0）—— 前置条件,独立、低风险、可以先做

和 4 个 IST 栈完全同样的写法（`k-gdt/src/lib.rs`），加一个专用内核栈供任何"未指定 IST"的 CPL3→CPL0 切换使用：

```rust
state.tss.privilege_stack_table[0] = {
    const STACK_SIZE: usize = 4096 * 8; // 中断帧 + 该中断自己的处理逻辑，比 IST 栈们更宽松
    static mut STACK: [u8; STACK_SIZE] = [0; STACK_SIZE];
    let stack_start = VirtAddr::from_ptr(core::ptr::addr_of!(STACK) as *const ());
    stack_start + STACK_SIZE
};
```

单 CPU 内核,一个静态数组够用（和 4 个 IST 栈的既有惯例一致）。这一步本身不改变任何行为（没有 ring3 代码会在开中断状态下运行,这个栈今天用不上),纯粹是"填一个洞",可以独立验证（QEMU 里确认现有全部探针不受影响）后单独提交。

### B. `SavedRing3Context`：复用 `TrapFrame` 的形状,不是新发明一个类型

`TrapFrame` 已经是"一份完整 ring3 现场"该有的形状。不新建结构体——直接给 `ring3_probe`（或者一个新的、专门给"恢复执行"用的姊妹模块）加一个能接收 `&TrapFrame` 并据此构造 `iretq` 帧、恢复全部通用寄存器的入口：

```rust
/// 和 enter_ring3 并列——不是"从入口点开始"，是"从一份完整现场恢复"。
/// user_cs/user_ss 仍需单独传入（TrapFrame 里的 cs/ss 是内核自己触发这次
/// fork 时的段选择子快照，不能直接拿来用；调用方总是知道目标域的正确值）。
pub(crate) unsafe extern "C" fn resume_ring3(frame: &TrapFrame, user_cs: u64, user_ss: u64) {
    // 同 enter_ring3 的 KERNEL_RESUME_RSP 一次性 setjmp 机制，
    // 但 iretq 帧从 frame.rip/frame.rsp/frame.rflags 取，
    // 且 iretq 前额外恢复 frame 里的全部 15 个通用寄存器
    // （enter_ring3 今天完全不碰这些，全部保持未初始化）。
}
```

### C. 捕获父进程 fork() 那一刻的现场

`syscall_entry` 的 trampoline（[ring3.rs:126](../../crates/gos-kernel/src/ring3.rs:126)）在调用 `rust_syscall_handler` 之前，已经把 `rcx`（用户 RIP）、`r11`（用户 RFLAGS）、`rbp`/`rbx`/`r12`-`r15` 压在栈上，`rax`/`rdi`/`rsi`/`rdx`/`r10`/`r8`/`r9` 还活在寄存器里——所有信息都在，只是从没被收集成一份连续的 `TrapFrame`。**这里有两条路，具体选哪条留到实现时定**：

1. **扩表**：`syscall_entry` 额外把 `rax`/`r10`/`r9`/`r8` 也压栈（目前只有原 shuffle 用到的那几个活在寄存器里，没压栈），凑齐一份和 `TrapFrame` 字段对得上的完整寄存器块，再把这块内存的指针作为第 7 个"隐藏"参数传给 `rust_syscall_handler`（C ABI 6 个寄存器参数已经被 6 个 syscall 参数占满，需要通过栈传或者复用某个不常用的参数槽）。**只在 `syscall_no == Fork` 时才需要这份完整现场**——其余分支要嫌麻烦可以只在 Fork 分支里做这次额外收集，不用动所有 syscall 的公共热路径。
2. **不改 trampoline，改用一次自陷**：`fork()` 不走 `syscall` 指令，走一次软中断（`int 0x80` 之类，需要给 IDT 新开一个门）——这样直接复用 `gos_trap_normalizer` 已经在维护的、天然完整的 `TrapFrame` 路径，完全不用碰 `syscall_entry`。代价是"两套 syscall 入口机制并存"，是否值得看实现时的实际难度对比。

两条路都要在隔离 QEMU 里独立验证"捕获到的现场，回填进 `resume_ring3`，能不多不少精确恢复到父进程原本会走的下一条指令"——用一个只发一次 `fork()` 就直接自己读回捕获值、和已知构造好的期望值比对的探针，不依赖任何真的父子分叉逻辑，先把"捕获-恢复"这个机制本身单独证明可靠（和 `cow_probe.rs`/`real_cow_fault_probe.rs` 一以贯之的纪律：先在最小闭环里证明机制，再接进真实调用路径）。

### D. `SyscallNo::Fork` + 谁是"当前正在 ring3 跑的模块"

新增 `SyscallNo::Fork = 0x09`。`rust_syscall_handler` 需要知道"这次系统调用是谁发起的"（今天完全不知道——`ring3_enter_domain` 是一次直接、同步的调用，没有把"当前活跃 handle"记录到任何地方）。加一个和 `ring3_probe::FIRED`/`KERNEL_RESUME_RSP` 同风格的单 CPU 全局槽位：

```rust
// gos-supervisor，紧挨 ring3_enter_domain
static CURRENT_RING3_MODULE: spin::Mutex<ModuleHandle> = spin::Mutex::new(ModuleHandle::ZERO);
```

`ring3_enter_domain`/`enter_loaded_module` 进入前写、返回后清零——单 CPU、严格同步嵌套调用下是安全的（和这个文件里其它"单 CPU 假设"的全局状态同一个论证）。`rust_syscall_handler` 的 Fork 分支：读 `CURRENT_RING3_MODULE`，调用 `gos_supervisor::fork_module_domain`，把步骤 C 捕获的现场（`rax` 字段强制改成 `0`——子进程视角的 `fork()` 返回值)存进新子 handle 关联的存储（`ModuleRecord` 加一个 `saved_context: Option<TrapFrame>` 字段，或者单独一张表，实现时定），返回值放子 handle 的数值（父进程视角的 `fork()` 返回值，POSIX 语义）。

### E. 触发子进程真正执行

新增 `gos_supervisor::resume_forked_child(handle) -> Result<(), SupervisorError>`：取出 `saved_context`，`Mapped` → 用步骤 B 的 `resume_ring3` 同步阻塞跑到子进程自己下一次 `ModuleReturn`/出错，成功后置 `Running`。**什么时候调用它是本规格唯一还需要现场决定的点**：`Fork` 系统调用处理里立刻内联触发（父进程要等子进程先跑完才拿回控制，`vfork()` 语义）还是只记录"已就绪"、留给一个显式触发点（新 shell 命令、或者以后的调度循环）——倾向于后者，理由是前者会让 `rust_syscall_handler` 自己再嵌套发起一次完整的 ring3 excursion，栈深度和"当前正在处理一次 syscall 的中途又整个再走一遍 syscall 入口机制"这类重入问题会更复杂，值得先用一个更简单、显式的触发点把整条链路跑通,再考虑要不要自动内联。

## 实现顺序

```
A（TSS.RSP0）—— 独立、低风险，先做，为"开中断跑 ring3 代码"清障
  └─→ B（resume_ring3：从完整现场恢复,而非从入口点开始）
        └─→ C（在 syscall 入口捕获父进程的完整现场——先用一个自证探针单独验证"捕获-恢复"机制本身）
              └─→ D（SyscallNo::Fork + CURRENT_RING3_MODULE + rust_syscall_handler 的 Fork 分支）
                    └─→ E（resume_forked_child：真正让子进程从捕获的现场往下跑）
                          └─→ 端到端探针：一个合成 ELF 发 fork()，父子两条路都被观测到各自正确的 RAX 和后续行为
```

## 验证计划

- 每个子步骤：`cargo check --workspace`（真实内核 target）+ 相关 host-test harness（`rust_syscall_handler`/`ring3_probe`/`resume_ring3` 这类活在 `gos-kernel` 二进制 crate 或 naked asm 里的部分不是 host-testable 的，走隔离 QEMU；`gos_supervisor::fork_module_domain`/`resume_forked_child`/`CURRENT_RING3_MODULE` 这类活在 `gos-supervisor` 库 crate 的部分照常走 `gos-supervisor-harness`）。
- 每个碰 `k-idt`/`ring3.rs`/`k-gdt` 共享路径的步骤，必须先在隔离 QEMU 实例验证（不碰用户可能在用的实时会话），参照本仓库这几周一贯的纪律（ring3-entry 挂死问题、Phase1-G CoW→#PF 的处理方式）。
- 端到端探针：新建一个合成 ELF（复用 `real_process_probe.rs`/`loader_probe.rs` 的 shellcode-构造手法），发一次 `Fork`，验证：(a) 父进程侧收到的返回值是子进程的 handle 数值，(b) 子进程侧收到的返回值是 `0`，(c) 子进程能看到父进程 fork 之前写入的内存内容（复用已经证明可靠的 CoW 机制），(d) 子进程自己的后续写入不影响父进程的视图（CoW 隔离性,同一件事 `real_cow_fault_probe.rs` 已经证明过一次，这里是在真实 fork 场景下再验一次而不是重新发明）。

## 实现时需要现场决定的点（已在正文标注，这里汇总）

- C：捕获父进程完整现场走"扩 `syscall_entry` trampoline"还是"新开一条软中断路径复用 `TrapFrame`"。
- E：子进程被 fork 出来后，是立刻内联触发执行（`vfork()` 语义）还是只标记就绪、留给显式触发点。
