//! The part of the Win32 API that console programs use.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;

use spin::Mutex;

use crate::crt;
use crate::files::{self, Event, Host, IoError, Object, OpenMode, Owner, Stat};
use crate::mem::{Space, EXEC, PAGE, READ, TOP, WRITE};
use crate::pe::{self, Symbol};
use crate::screen::{ECHO, ICANON, ISIG};
use crate::win::*;
use crate::world::Tid;

const FAILED: u64 = u64::MAX;
const WAIT_TIMEOUT: u64 = 258;
const FOREVER: u32 = u32::MAX;
const PSEUDO_TOKEN: u64 = 0xFFFF_FFFF_FFFF_FFFC;

apis! { c, name;
    // ── Process and environment ──────────────────────────────────────────
    "GetLastError" | "RtlGetLastWin32Error" => c.last_error()?.into(),
    "SetLastError" | "RtlSetLastWin32Error" => {
        let code = c.int(0)?;
        c.set_last_error(code);
        0
    },
    "ExitProcess" | "RtlExitUserProcess" => {
        let code = c.int(0)?;
        c.exit_process(code)?
    },
    "TerminateProcess" => {
        let code = c.int(1)?;
        match c.a(0).and_then(|h| c.object(h))? {
            Object::Process(pid) => c.w.end_process(c.h, pid, i64::from(code) << 8),
            _ => return fail(INVALID_HANDLE),
        }
        1
    },
    "GetCurrentProcess" => u64::MAX,
    "GetCurrentThread" => u64::MAX - 1,
    "GetCurrentProcessId" => c.pid.into(),
    "GetCurrentThreadId" => c.tid.into(),
    "GetProcessId" => match c.a(0).and_then(|h| c.object(h))? {
        Object::Process(pid) => pid.into(),
        _ => return fail(INVALID_HANDLE),
    },
    "GetExitCodeProcess" => {
        let (h, at) = (c.a(0)?, c.a(1)?);
        let Object::Process(pid) = c.object(h)? else { return fail(INVALID_HANDLE) };
        let code = c.w.procs.get(&pid).map_or(Some(0), |p| p.status).map_or(259, exit_code);
        c.mem()?.put_u32(at, code)?;
        1
    },
    "GetCommandLineA" => c.state()?.command.0,
    "GetCommandLineW" => c.state()?.command.1,
    "GetStartupInfoW" | "GetStartupInfoA" => {
        let at = c.a(0)?;
        let mem = c.mem()?;
        mem.fill(at, 104, 0)?;
        mem.put_u32(at, 104)?;
        for i in 0..3 {
            mem.put_u64(at + 80 + 8 * i, handle(i as i32))?;
        }
        0
    },
    "GetEnvironmentVariableW" | "GetEnvironmentVariableA" => {
        let (key, at, room) = (c.either(name, 0)?, c.a(1)?, c.int(2)?);
        match variable_named(c, &key)? {
            Some(v) => c.give(name.ends_with('W'), at, room.into(), &v)?,
            None => return fail(ENVVAR_NOT_FOUND),
        }
    },
    "SetEnvironmentVariableW" | "SetEnvironmentVariableA" => {
        let key = c.either(name, 0)?;
        let v = if c.a(1)? == 0 { None } else { Some(c.either(name, 1)?) };
        set_variable(c, &key, v)?;
        1
    },
    "GetEnvironmentStringsW" => {
        let mut all: Vec<u8> = Vec::new();
        for line in c.p()?.environment_list() {
            all.extend(line.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
        }
        all.extend([0; 4]);
        let at = c.alloc(all.len() as u64)?;
        c.mem()?.write(at, &all)?;
        at
    },
    "GetEnvironmentStrings" | "GetEnvironmentStringsA" => {
        let mut all = c.p()?.environment_list().join("\0").into_bytes();
        all.extend([0; 2]);
        let at = c.alloc(all.len() as u64)?;
        c.mem()?.write(at, &all)?;
        at
    },
    "FreeEnvironmentStringsW" | "FreeEnvironmentStringsA" => {
        let at = c.a(0)?;
        let p = c.p()?;
        p.win.heap.free(&mut p.mem, at).is_some().into()
    },
    "ExpandEnvironmentStringsW" | "ExpandEnvironmentStringsA" => {
        let (text, at, room) = (c.either(name, 0)?, c.a(1)?, c.int(2)?);
        let mut out = String::new();
        let mut parts = text.split('%');
        out.push_str(parts.next().unwrap_or(""));
        while let Some(key) = parts.next() {
            match (variable_named(c, key)?, parts.next()) {
                (Some(v), Some(rest)) => out = out + &v + rest,
                (_, rest) => out = format!("{out}%{key}{}{}", if rest.is_some() { "%" } else { "" }, rest.unwrap_or("")),
            }
        }
        let n = c.give(name.ends_with('W'), at, room.into(), &out)?;
        if n < room.into() { n + 1 } else { n }
    },
    "GetVersion" => 10 | 19045 << 16,
    "GetVersionExW" | "GetVersionExA" | "RtlGetVersion" => {
        let at = c.a(0)?;
        for (i, v) in [10, 0, 19045, 2].into_iter().enumerate() {
            c.mem()?.put_u32(at + 4 + 4 * i as u64, v)?;
        }
        u64::from(name != "RtlGetVersion")
    },
    "RtlGetNtVersionNumbers" => {
        for (i, v) in [10, 0, 19045].into_iter().enumerate() {
            let at = c.a(i as u64)?;
            c.mem()?.put_u32(at, v)?;
        }
        0
    },
    "RtlGetCurrentPeb" => PEB,
    "VerSetConditionMask" => c.a(0)?,
    "VerifyVersionInfoW" | "VerifyVersionInfoA" => 1,
    "GetSystemInfo" | "GetNativeSystemInfo" => {
        let at = c.a(0)?;
        let mem = c.mem()?;
        mem.put_u32(at, 9)?;
        mem.put_u32(at + 4, PAGE as u32)?;
        mem.put_u64(at + 8, 0x1_0000)?;
        mem.put_u64(at + 16, TOP - 0x1_0001)?;
        mem.put_u64(at + 24, 1)?;
        mem.put_u32(at + 32, 1)?;
        mem.put_u32(at + 36, 8664)?;
        mem.put_u32(at + 40, 0x1_0000)?;
        mem.put_u32(at + 44, 6)?;
        0
    },
    "GlobalMemoryStatusEx" => {
        let at = c.a(0)?;
        let used = c.mem()?.resident() as u64 * PAGE;
        let total = 256u64 << 20;
        let mem = c.mem()?;
        mem.put_u32(at + 4, (used * 100 / total) as u32)?;
        for (i, v) in [total, total.saturating_sub(used), total, total.saturating_sub(used), TOP, TOP - used, 0].into_iter().enumerate() {
            mem.put_u64(at + 8 + 8 * i as u64, v)?;
        }
        1
    },
    "IsProcessorFeaturePresent" => matches!(c.int(0)?, 2 | 3 | 6 | 8 | 9 | 10 | 12).into(),
    "IsDebuggerPresent" | "IsThreadAFiber" => 0,
    "IsWow64Process" | "CheckRemoteDebuggerPresent" => {
        let at = c.a(1)?;
        c.mem()?.put_u32(at, 0)?;
        1
    },
    "GetProcessAffinityMask" => {
        let (a, b) = (c.a(1)?, c.a(2)?);
        c.mem()?.put_u64(a, 1)?;
        c.mem()?.put_u64(b, 1)?;
        1
    },
    "SetProcessAffinityMask" | "SetThreadAffinityMask" | "SetPriorityClass" | "SetThreadPriority" | "SetProcessPriorityBoost"
    | "SetThreadPriorityBoost" | "SetThreadStackGuarantee" | "SetConsoleCtrlHandler" | "SetThreadDescription" | "HeapSetInformation"
    | "SetProcessDEPPolicy" | "SetHandleInformation" | "SetDllDirectoryW" | "SetDllDirectoryA" | "SetDefaultDllDirectories"
    | "FlushInstructionCache" | "SetFileTime" | "LockFile" | "LockFileEx" | "UnlockFile" | "UnlockFileEx" | "CancelIo" | "CancelIoEx"
    | "FlushConsoleInputBuffer" | "SetConsoleCursorInfo" | "SetConsoleActiveScreenBuffer" | "DisableThreadLibraryCalls"
    | "HeapValidate" | "SetFileAttributesW" | "SetFileAttributesA" | "SetConsoleScreenBufferSize" | "SetConsoleWindowInfo"
    | "SetProcessWorkingSetSize" | "HeapDestroy" | "SetProcessShutdownParameters" | "RevertToSelf" | "VirtualLock" | "VirtualUnlock" => 1,
    "GetPriorityClass" => 0x20,
    "GetThreadPriority" | "SetErrorMode" | "GetErrorMode" | "SetThreadErrorMode" | "WerGetFlags" | "WerSetFlags" | "SetThreadUILanguage"
    | "GetThreadDescription" | "DebugBreak" | "GetThreadPreferredUILanguages" | "SetThreadExecutionState" | "timeBeginPeriod"
    | "timeEndPeriod" | "WerRegisterMemoryBlock" | "NtSetInformationThread" | "CoInitialize" | "CoInitializeEx" | "CoUninitialize"
    | "GetProcessHeaps" | "GetNumaHighestNodeNumber" => 0,
    "OutputDebugStringA" | "OutputDebugStringW" => 0,
    "GetActiveProcessorCount" | "GetMaximumProcessorCount" | "GetActiveProcessorGroupCount" | "GetMaximumProcessorGroupCount" => 1,
    "GetCurrentProcessorNumber" | "NtGetCurrentProcessorNumber" => 0,
    "GetCurrentProcessorNumberEx" => {
        let at = c.a(0)?;
        c.mem()?.put_u32(at, 0)?;
        0
    },
    "GetLogicalProcessorInformation" | "GetLogicalProcessorInformationEx" => return fail(NOT_SUPPORTED),
    "OpenProcessToken" | "OpenThreadToken" => {
        let at = c.a(if name == "OpenProcessToken" { 2 } else { 3 })?;
        c.mem()?.put_u64(at, PSEUDO_TOKEN)?;
        1
    },
    "GetTokenInformation" | "OpenProcess" | "LookupPrivilegeValueW" | "AdjustTokenPrivileges" => return fail(ACCESS_DENIED),
    "IsUserAnAdmin" => 0,
    "GetUserNameW" | "GetUserNameA" | "GetComputerNameW" | "GetComputerNameA" | "GetComputerNameExW" => {
        let (at, size) = if name == "GetComputerNameExW" { (1, 2) } else { (0, 1) };
        let (at, size) = (c.a(at)?, c.a(size)?);
        let room = c.mem()?.u32(size)?;
        let n = c.give(!name.ends_with('A'), at, room.into(), "gos")?;
        c.mem()?.put_u32(size, n as u32 + u32::from(name.starts_with("GetUser") && n < room.into()))?;
        (n < room.into()).into()
    },
    "GetProcessTimes" | "GetThreadTimes" => {
        let now = c.h.now() / 100;
        for (i, v) in [file_time(c.h.clock()) - now, 0, 0, now].into_iter().enumerate() {
            let at = c.a(1 + i as u64)?;
            c.mem()?.put_u64(at, v)?;
        }
        1
    },
    "GetProcessMemoryInfo" | "K32GetProcessMemoryInfo" => {
        let (at, len) = (c.a(1)?, c.int(2)?);
        let used = c.mem()?.resident() as u64 * PAGE;
        c.mem()?.fill(at + 4, u64::from(len.clamp(4, 80)) - 4, 0)?;
        c.mem()?.put_u64(at + 8, used)?;
        c.mem()?.put_u64(at + 16, used)?;
        1
    },
    "CreateProcessW" | "CreateProcessA" => create_process(c, name.ends_with('W'))?,
    "InitializeProcThreadAttributeList" => {
        let (list, size) = (c.a(0)?, c.a(3)?);
        c.mem()?.put_u64(size, 64)?;
        if list == 0 {
            return fail(INSUFFICIENT_BUFFER);
        }
        1
    },
    "UpdateProcThreadAttribute" => 1,
    "DeleteProcThreadAttributeList" => 0,

    // ── Modules ──────────────────────────────────────────────────────────
    "GetModuleHandleW" | "GetModuleHandleA" => {
        if c.a(0)? == 0 {
            return Ok(Some(c.state()?.modules[0].base));
        }
        let dll = c.either(name, 0)?;
        module_named(c, &dll)?.ok_or(Stop::Error(MOD_NOT_FOUND, 0))?
    },
    "GetModuleHandleExW" | "GetModuleHandleExA" => {
        let (flags, what, at) = (c.int(0)?, c.a(1)?, c.a(2)?);
        let found = if what == 0 {
            Some(c.state()?.modules[0].base)
        } else if flags & 4 != 0 {
            c.state()?.modules.iter().find(|m| (m.base..m.base + m.size).contains(&what)).map(|m| m.base)
        } else {
            let dll = c.either(name, 1)?;
            module_named(c, &dll)?
        };
        c.mem()?.put_u64(at, found.unwrap_or(0))?;
        found.map(|_| 1).ok_or(Stop::Error(MOD_NOT_FOUND, 0))?
    },
    "LoadLibraryW" | "LoadLibraryA" | "LoadLibraryExW" | "LoadLibraryExA" => {
        let asked = c.either(name, 0)?;
        if let Some(base) = module_named(c, &asked)? {
            return Ok(Some(base));
        }
        let dll = file_part(&asked);
        let first = c.state()?.modules.len();
        let result = if asked.contains(['\\', '/']) {
            let path = c.resolve(&asked)?;
            let Some(p) = c.w.procs.get_mut(&c.pid) else { return Err(Stop::Kept) };
            if c.h.stat(&path).is_some() { pe::add(c.h, p, &path) } else { Err(String::new()) }
        } else {
            let Some(p) = c.w.procs.get_mut(&c.pid) else { return Err(Stop::Kept) };
            pe::need(c.h, p, &dll)
        };
        match result {
            Ok(order) if !order.is_empty() => {
                let base = c.state()?.modules[first].base;
                c.attach(&order, base)?
            }
            _ => return fail(MOD_NOT_FOUND),
        }
    },
    "FreeLibrary" | "FreeLibraryAndExitThread" => 1,
    "GetProcAddress" => {
        let (module, wanted) = (c.a(0)?, c.a(1)?);
        let symbol = if wanted < 0x1_0000 { Symbol::Ordinal(wanted as u32) } else { Symbol::Name(c.text(1)?) };
        let own = c.state()?.modules.iter().find(|m| m.base == module).map(|m| m.name.clone());
        let dll = own.or(library_name(module).map(String::from)).ok_or(Stop::Error(INVALID_HANDLE, 0))?;
        pe::resolve(c.p()?, &dll, &symbol, 0).ok_or(Stop::Error(PROC_NOT_FOUND, 0))?
    },
    "GetModuleFileNameW" | "GetModuleFileNameA" | "K32GetModuleFileNameExW" | "GetModuleFileNameExW" => {
        let first = u64::from(name.contains("Ex"));
        let (module, at, room) = (c.a(first)?, c.a(first + 1)?, c.int(first + 2)?);
        let modules = &c.state()?.modules;
        let path = match modules.iter().find(|m| m.base == module).or(modules.first().filter(|_| module == 0)) {
            Some(m) => dos_path(&m.path),
            None => format!("C:\\Windows\\System32\\{}", library_name(module).ok_or(Stop::Error(INVALID_HANDLE, 0))?),
        };
        let n = c.give(!name.ends_with('A'), at, room.into(), &path)?;
        n.min(room.into())
    },
    "EnumProcessModules" | "K32EnumProcessModules" => {
        let (at, room, needed) = (c.a(1)?, c.int(2)?, c.a(3)?);
        let bases: Vec<u64> = c.state()?.modules.iter().map(|m| m.base).collect();
        for (i, base) in bases.iter().enumerate().take(room as usize / 8) {
            c.mem()?.put_u64(at + 8 * i as u64, *base)?;
        }
        c.mem()?.put_u32(needed, 8 * bases.len() as u32)?;
        1
    },

    // ── Memory ───────────────────────────────────────────────────────────
    "GetProcessHeap" | "HeapCreate" => HEAP,
    "HeapAlloc" | "RtlAllocateHeap" => {
        let size = c.a(2)?;
        c.alloc(size)?
    },
    "HeapFree" | "RtlFreeHeap" => {
        let at = c.a(2)?;
        free(c, at)?
    },
    "HeapReAlloc" | "RtlReAllocateHeap" => {
        let (at, size) = (c.a(2)?, c.a(3)?);
        let p = c.p()?;
        let old = Heap::size(&mut p.mem, at).ok_or(Stop::Error(INVALID_PARAMETER, 0))?;
        let new = p.win.heap.realloc(&mut p.mem, at, size).ok_or(Stop::Error(NOT_ENOUGH_MEMORY, 0))?;
        if size > old {
            p.mem.fill(new + old, size - old, 0)?;
        }
        new
    },
    "HeapSize" => {
        let at = c.a(2)?;
        Heap::size(c.mem()?, at).ok_or(Stop::Error(INVALID_PARAMETER, FAILED))?
    },
    "LocalAlloc" | "GlobalAlloc" => {
        let size = c.a(1)?;
        c.alloc(size)?
    },
    "LocalFree" | "GlobalFree" => {
        let at = c.a(0)?;
        free(c, at)?;
        0
    },
    "GlobalLock" | "LocalLock" | "GlobalUnlock" | "EncodePointer" | "DecodePointer" | "RtlEncodePointer" | "RtlDecodePointer" => c.a(0)?,
    "VirtualAlloc" | "VirtualAllocEx" | "VirtualAlloc2" => {
        let i = u64::from(name != "VirtualAlloc");
        let (at, len, kind, access) = (c.a(i)?, c.a(i + 1)?, c.int(i + 2)?, c.int(i + 3)?);
        virtual_alloc(c, at, len, kind, access)?
    },
    "VirtualFree" | "VirtualFreeEx" => {
        let i = u64::from(name != "VirtualFree");
        let (at, len, kind) = (c.a(i)?, c.a(i + 1)?, c.int(i + 2)?);
        let p = c.p()?;
        if kind & 0x8000 != 0 {
            let len = p.win.regions.remove(&at).ok_or(Stop::Error(INVALID_PARAMETER, 0))?;
            p.mem.unmap(at, len);
        } else {
            let len = if len == 0 { p.win.regions.get(&at).copied().unwrap_or(0) } else { len };
            p.mem.discard(at, len);
            p.mem.protect(at, len, 0).ok_or(Stop::Error(INVALID_PARAMETER, 0))?;
        }
        1
    },
    "VirtualProtect" | "VirtualProtectEx" => {
        let i = u64::from(name != "VirtualProtect");
        let (at, len, access, old) = (c.a(i)?, c.a(i + 1)?, c.int(i + 2)?, c.a(i + 3)?);
        let mem = c.mem()?;
        let before = protection(mem.query(at).2.unwrap_or(0));
        mem.protect(at, len, access_of(access)).ok_or(Stop::Error(487, 0))?;
        mem.put_u32(old, before)?;
        1
    },
    "VirtualQuery" | "VirtualQueryEx" => {
        let i = u64::from(name != "VirtualQuery");
        let (at, out) = (c.a(i)?, c.a(i + 1)?);
        if at >= TOP {
            return fail(INVALID_PARAMETER);
        }
        let p = c.p()?;
        let (start, end, access) = p.mem.query(at);
        let region = p.win.regions.range(..=at).next_back().filter(|(&b, &len)| at < b + len).map(|(&b, _)| (b, false));
        let image = p.win.modules.iter().find(|m| (m.base..m.base + m.size).contains(&at)).map(|m| (m.base, true));
        let (base, image) = region.or(image).unwrap_or((start, false));
        let page = at & !(PAGE - 1);
        let _ = start;
        let state = match access {
            None => 0x1_0000,
            Some(0) if !image => 0x2000,
            Some(_) => 0x1000,
        };
        p.mem.put_u64(out, page)?;
        p.mem.put_u64(out + 8, if access.is_some() { base } else { 0 })?;
        p.mem.put_u64(out + 16, if access.is_some() { 4 } else { 0 })?;
        p.mem.put_u64(out + 24, end - page)?;
        p.mem.put_u32(out + 32, state)?;
        p.mem.put_u32(out + 36, if state == 0x1000 { protection(access.unwrap_or(0)) } else { 1 })?;
        p.mem.put_u32(out + 40, if access.is_none() { 0 } else if image { 0x100_0000 } else { 0x2_0000 })?;
        48
    },
    "CreateFileMappingW" | "CreateFileMappingA" | "MapViewOfFile" | "MapViewOfFileEx" => return fail(NOT_SUPPORTED),
    "UnmapViewOfFile" | "FlushViewOfFile" => return fail(INVALID_PARAMETER),
    "IsBadReadPtr" | "IsBadWritePtr" => {
        let (at, len) = (c.a(0)?, c.a(1)?);
        (len > 0 && c.mem()?.bytes(at, len.min(1 << 20)).is_err()).into()
    },
    "RtlMoveMemory" | "RtlCopyMemory" => {
        let (to, from, len) = (c.a(0)?, c.a(1)?, c.a(2)?);
        copy(c.mem()?, to, from, len)?;
        to
    },
    "RtlZeroMemory" => {
        let (to, len) = (c.a(0)?, c.a(1)?);
        c.mem()?.fill(to, len, 0)?;
        0
    },
    "RtlFillMemory" => {
        let (to, len, byte) = (c.a(0)?, c.a(1)?, c.a(2)?);
        c.mem()?.fill(to, len, byte as u8)?;
        0
    },

    // ── Threads ──────────────────────────────────────────────────────────
    "CreateThread" => {
        let (stack, function, arg, flags, id) = (c.a(1)?, c.a(2)?, c.a(3)?, c.int(4)?, c.a(5)?);
        let (h, tid) = c.create_thread(function, arg, stack, flags & 4 != 0)?;
        if id != 0 {
            c.mem()?.put_u32(id, tid)?;
        }
        h
    },
    "ExitThread" | "RtlExitUserThread" => {
        let code = c.int(0)?;
        c.exit_thread(code)?
    },
    "TerminateThread" => {
        let (h, code) = (c.a(0)?, c.int(1)?);
        let tid = thread_of(c, h)?;
        c.w.end_task(c.h, tid, i64::from(code) << 8);
        1
    },
    "SuspendThread" | "ResumeThread" | "NtSuspendThread" | "NtResumeThread" => {
        let h = c.a(0)?;
        let tid = thread_of(c, h)?;
        let Some(task) = c.w.tasks.get_mut(&tid) else { return Err(Stop::Error(ACCESS_DENIED, 0xFFFF_FFFF)) };
        let before = task.win.suspended;
        task.win.suspended = if name.ends_with("SuspendThread") { before + 1 } else { before.saturating_sub(1) };
        before.into()
    },
    "GetExitCodeThread" => {
        let (h, at) = (c.a(0)?, c.a(1)?);
        let Object::Thread(_, exit) = c.object(h)? else { return fail(INVALID_HANDLE) };
        let code = exit.lock().unwrap_or(259);
        c.mem()?.put_u32(at, code)?;
        1
    },
    "GetThreadId" => {
        let h = c.a(0)?;
        thread_of(c, h)?.into()
    },
    "GetCurrentThreadStackLimits" => {
        let (low, high) = c.thread()?.stack;
        let (a, b) = (c.a(0)?, c.a(1)?);
        c.mem()?.put_u64(a, low)?;
        c.mem()?.put_u64(b, high)?;
        0
    },
    "Sleep" | "SleepEx" => {
        let ms = c.int(0)?;
        if ms == 0 && !c.w.is_waiting(c.tid) {
            // Let the others have a turn.
            return Ok(Some(0));
        }
        c.wait_ms(ms)?;
        0
    },
    "SwitchToThread" => 1,
    "TlsAlloc" => c.new_tls(None)?,
    "FlsAlloc" => {
        let destructor = c.a(0)?;
        c.new_tls(Some(destructor))?
    },
    "TlsFree" | "FlsFree" => {
        let slot = c.int(0)?;
        let state = c.state()?;
        state.fls.remove(&slot);
        state.tls.remove(&slot).into()
    },
    "TlsGetValue" | "FlsGetValue" | "TlsGetValue2" | "FlsGetValue2" => {
        let slot = c.int(0)?;
        let at = c.tls_slot(slot)?;
        c.set_last_error(0);
        c.mem()?.u64(at)?
    },
    "TlsSetValue" | "FlsSetValue" => {
        let (slot, v) = (c.int(0)?, c.a(1)?);
        let at = c.tls_slot(slot)?;
        c.mem()?.put_u64(at, v)?;
        1
    },

    // ── Waiting ──────────────────────────────────────────────────────────
    "WaitForSingleObject" | "WaitForSingleObjectEx" => {
        let (h, ms) = (c.a(0)?, c.int(1)?);
        wait_for(c, &[h], false, ms)?
    },
    "WaitForMultipleObjects" | "WaitForMultipleObjectsEx" => {
        let (count, at, all, ms) = (c.int(0)?, c.a(1)?, c.int(2)?, c.int(3)?);
        if count == 0 || count > 64 {
            return Err(Stop::Error(INVALID_PARAMETER, 0xFFFF_FFFF));
        }
        let handles = (0..u64::from(count)).map(|i| Ok(c.mem()?.u64(at + 8 * i)?)).collect::<Result<Vec<_>>>()?;
        wait_for(c, &handles, all != 0, ms)?
    },
    "SignalObjectAndWait" => {
        let (signal, h, ms) = (c.a(0)?, c.a(1)?, c.int(2)?);
        if !c.w.is_waiting(c.tid) {
            release_object(c, signal)?;
        }
        wait_for(c, &[h], false, ms)?
    },
    "CreateEventW" | "CreateEventA" => {
        let (manual, set) = (c.int(1)?, c.int(2)?);
        let event = Event { count: u64::from(set != 0), manual: manual != 0, max: 1 };
        c.install(Object::Event(Arc::new(Mutex::new(event))))?
    },
    "CreateEventExW" | "CreateEventExA" => {
        let flags = c.int(2)?;
        let event = Event { count: u64::from(flags & 2 != 0), manual: flags & 1 != 0, max: 1 };
        c.install(Object::Event(Arc::new(Mutex::new(event))))?
    },
    "SetEvent" | "NtSetEvent" | "PulseEvent" => {
        let h = c.a(0)?;
        event_of(c, h)?.lock().count = 1;
        c.w.events += 1;
        1
    },
    "ResetEvent" => {
        let h = c.a(0)?;
        event_of(c, h)?.lock().count = 0;
        1
    },
    "CreateSemaphoreW" | "CreateSemaphoreA" | "CreateSemaphoreExW" => {
        let (count, max) = (c.int(1)?, c.int(2)?);
        let event = Event { count: count.into(), manual: false, max: max.into() };
        c.install(Object::Event(Arc::new(Mutex::new(event))))?
    },
    "ReleaseSemaphore" => {
        let (h, n, before) = (c.a(0)?, c.int(1)?, c.a(2)?);
        let event = event_of(c, h)?;
        let old = event.lock().count;
        if old + u64::from(n) > event.lock().max {
            return fail(298);
        }
        event.lock().count += u64::from(n);
        if before != 0 {
            c.mem()?.put_u32(before, old as u32)?;
        }
        c.w.events += 1;
        1
    },
    "CreateMutexW" | "CreateMutexA" | "CreateMutexExW" => {
        let own = c.int(if name.contains("Ex") { 2 } else { 1 })? & 1 != 0;
        let owner = Owner { task: if own { c.tid } else { 0 }, depth: own.into() };
        c.install(Object::Mutex(Arc::new(Mutex::new(owner))))?
    },
    "ReleaseMutex" => {
        let h = c.a(0)?;
        release_object(c, h)?
    },
    "OpenEventW" | "OpenEventA" | "OpenMutexW" | "OpenMutexA" | "OpenSemaphoreW" => return fail(FILE_NOT_FOUND),
    "CreateWaitableTimerW" | "CreateWaitableTimerExW" | "CreateWaitableTimerA" => {
        let manual = c.int(if name.contains("Ex") { 2 } else { 1 })? & 1 != 0;
        // The time it goes off is kept in `max`.
        c.install(Object::Timer(Arc::new(Mutex::new(Event { count: 0, manual, max: u64::MAX }))))?
    },
    "SetWaitableTimer" | "SetWaitableTimerEx" => {
        let (h, at) = (c.a(0)?, c.a(1)?);
        let due = c.mem()?.u64(at)? as i64;
        let (now, clock) = (c.h.now(), file_time(c.h.clock()));
        let away = if due < 0 { due.unsigned_abs() } else { (due as u64).saturating_sub(clock) };
        let Object::Timer(timer) = c.object(h)? else { return fail(INVALID_HANDLE) };
        let mut timer = timer.lock();
        (timer.count, timer.max) = (0, now.saturating_add(away.saturating_mul(100)));
        c.w.events += 1;
        1
    },
    "CancelWaitableTimer" => {
        let h = c.a(0)?;
        let Object::Timer(timer) = c.object(h)? else { return fail(INVALID_HANDLE) };
        timer.lock().max = u64::MAX;
        1
    },

    // Critical sections: only the owner and the depth are used.
    "InitializeCriticalSection" | "RtlInitializeCriticalSection" | "InitializeCriticalSectionAndSpinCount"
    | "InitializeCriticalSectionEx" => {
        let at = c.a(0)?;
        let mem = c.mem()?;
        mem.fill(at, 40, 0)?;
        mem.put_u32(at + 8, u32::MAX)?;
        1
    },
    "DeleteCriticalSection" | "RtlDeleteCriticalSection" => 0,
    "SetCriticalSectionSpinCount" => 0,
    "EnterCriticalSection" | "RtlEnterCriticalSection" => {
        let at = c.a(0)?;
        if !enter_section(c, at)? {
            return Err(Stop::Wait(None));
        }
        0
    },
    "TryEnterCriticalSection" | "RtlTryEnterCriticalSection" => {
        let at = c.a(0)?;
        enter_section(c, at)?.into()
    },
    "LeaveCriticalSection" | "RtlLeaveCriticalSection" => {
        let at = c.a(0)?;
        leave_section(c, at)?;
        0
    },
    "InitializeSRWLock" | "RtlInitializeSRWLock" | "InitializeConditionVariable" | "RtlInitializeConditionVariable"
    | "InitOnceInitialize" => {
        let at = c.a(0)?;
        c.mem()?.put_u64(at, 0)?;
        0
    },
    "AcquireSRWLockExclusive" | "RtlAcquireSRWLockExclusive" | "AcquireSRWLockShared" | "RtlAcquireSRWLockShared" => {
        let at = c.a(0)?;
        if !take_srw(c, at, name.ends_with("Shared"))? {
            return Err(Stop::Wait(None));
        }
        0
    },
    "TryAcquireSRWLockExclusive" | "TryAcquireSRWLockShared" => {
        let at = c.a(0)?;
        take_srw(c, at, name.ends_with("Shared"))?.into()
    },
    "ReleaseSRWLockExclusive" | "RtlReleaseSRWLockExclusive" | "ReleaseSRWLockShared" | "RtlReleaseSRWLockShared" => {
        let at = c.a(0)?;
        drop_srw(c, at)?;
        0
    },
    "SleepConditionVariableCS" | "SleepConditionVariableSRW" => {
        let (variable, lock, ms) = (c.a(0)?, c.a(1)?, c.int(2)?);
        let section = name.ends_with("CS");
        let shared = !section && c.int(3)? & 1 != 0;
        if !c.thread()?.released {
            if section { leave_section(c, lock)? } else { drop_srw(c, lock)? }
            c.thread()?.released = true;
            set_sleep(c, variable)?;
        }
        if sleeps(c)? && !c.thread()?.expired {
            c.wait_ms(ms)?;
            c.thread()?.expired = true;
            set_sleep(c, 0)?;
        }
        let taken = if section { enter_section(c, lock)? } else { take_srw(c, lock, shared)? };
        if !taken {
            return Err(Stop::Wait(None));
        }
        if c.thread()?.expired {
            return fail(TIMEOUT);
        }
        1
    },
    "WakeConditionVariable" | "RtlWakeConditionVariable" | "WakeByAddressSingle" | "RtlWakeAddressSingle" => {
        let at = c.a(0)?;
        c.w.wake(c.pid, at, 1);
        0
    },
    "WakeAllConditionVariable" | "RtlWakeAllConditionVariable" | "WakeByAddressAll" | "RtlWakeAddressAll" => {
        let at = c.a(0)?;
        c.w.wake(c.pid, at, usize::MAX);
        0
    },
    "WaitOnAddress" => {
        let (at, compare, size, ms) = (c.a(0)?, c.a(1)?, c.a(2)?, c.int(3)?);
        if !c.w.is_waiting(c.tid) {
            let size = size.min(8);
            if c.mem()?.bytes(at, size)? != c.mem()?.bytes(compare, size)? {
                return Ok(Some(1));
            }
            set_sleep(c, at)?;
        } else if !sleeps(c)? {
            return Ok(Some(1));
        }
        c.wait_ms(ms)?;
        return fail(TIMEOUT);
    },
    "InitOnceBeginInitialize" => {
        let (at, flags, pending, context) = (c.a(0)?, c.int(1)?, c.a(2)?, c.a(3)?);
        let v = c.mem()?.u64(at)?;
        match v & 3 {
            2 => {
                c.mem()?.put_u32(pending, 0)?;
                if context != 0 {
                    c.mem()?.put_u64(context, v & !3)?;
                }
            }
            _ if flags & 1 != 0 => return fail(31),
            1 if flags & 2 == 0 => return Err(Stop::Wait(None)),
            _ => {
                c.mem()?.put_u64(at, 1)?;
                c.mem()?.put_u32(pending, 1)?;
            }
        }
        1
    },
    "InitOnceComplete" => {
        let (at, flags, context) = (c.a(0)?, c.int(1)?, c.a(2)?);
        c.mem()?.put_u64(at, if flags & 4 != 0 { 0 } else { context & !3 | 2 })?;
        c.w.events += 1;
        1
    },
    "InitOnceExecuteOnce" => {
        let (at, function, parameter, context) = (c.a(0)?, c.a(1)?, c.a(2)?, c.a(3)?);
        let v = c.mem()?.u64(at)?;
        match v & 3 {
            2 => {
                if context != 0 {
                    c.mem()?.put_u64(context, v & !3)?;
                }
                1
            }
            1 => return Err(Stop::Wait(None)),
            _ => {
                c.mem()?.put_u64(at, 1)?;
                c.enter(function, &[at, parameter, context], What::Once(at, context))?
            }
        }
    },
    "InitializeSListHead" | "RtlInitializeSListHead" => {
        let at = c.a(0)?;
        c.mem()?.fill(at, 16, 0)?;
        0
    },
    "InterlockedPushEntrySList" | "RtlInterlockedPushEntrySList" => {
        let (list, entry) = (c.a(0)?, c.a(1)?);
        let old = c.mem()?.u64(list + 8)?;
        c.mem()?.put_u64(entry, old)?;
        c.mem()?.put_u64(list + 8, entry)?;
        old
    },
    "InterlockedFlushSList" | "RtlInterlockedFlushSList" => {
        let list = c.a(0)?;
        let old = c.mem()?.u64(list + 8)?;
        c.mem()?.put_u64(list + 8, 0)?;
        old
    },
    "CreateIoCompletionPort" => match c.a(1)? {
        0 => c.install(Object::Port(Arc::default()))?,
        port => port,
    },
    "PostQueuedCompletionStatus" => {
        let (h, bytes, key, overlapped) = (c.a(0)?, c.a(1)?, c.a(2)?, c.a(3)?);
        let Object::Port(port) = c.object(h)? else { return fail(INVALID_HANDLE) };
        port.lock().push_back([key, overlapped, bytes & 0xFFFF_FFFF]);
        c.w.events += 1;
        1
    },
    "GetQueuedCompletionStatusEx" => {
        let (h, out, room, count, ms) = (c.a(0)?, c.a(1)?, c.int(2)?, c.a(3)?, c.int(4)?);
        let Object::Port(port) = c.object(h)? else { return fail(INVALID_HANDLE) };
        let items: Vec<[u64; 3]> = {
            let mut port = port.lock();
            let n = port.len().min(room as usize);
            port.drain(..n).collect()
        };
        if items.is_empty() {
            c.wait_ms(ms)?;
            return fail(WAIT_TIMEOUT as u32);
        }
        for (i, [key, overlapped, bytes]) in items.iter().enumerate() {
            for (k, v) in [*key, *overlapped, 0, *bytes].into_iter().enumerate() {
                c.mem()?.put_u64(out + 32 * i as u64 + 8 * k as u64, v)?;
            }
        }
        c.mem()?.put_u32(count, items.len() as u32)?;
        1
    },
    "GetQueuedCompletionStatus" => {
        let (h, bytes, key, overlapped, ms) = (c.a(0)?, c.a(1)?, c.a(2)?, c.a(3)?, c.int(4)?);
        let Object::Port(port) = c.object(h)? else { return fail(INVALID_HANDLE) };
        let Some(item) = port.lock().pop_front() else {
            c.wait_ms(ms)?;
            c.mem()?.put_u64(overlapped, 0)?;
            return fail(WAIT_TIMEOUT as u32);
        };
        c.mem()?.put_u32(bytes, item[2] as u32)?;
        c.mem()?.put_u64(key, item[0])?;
        c.mem()?.put_u64(overlapped, item[1])?;
        1
    },

    // ── Time ─────────────────────────────────────────────────────────────
    "GetTickCount" | "timeGetTime" => c.h.now() / 1_000_000 & 0xFFFF_FFFF,
    "GetTickCount64" => c.h.now() / 1_000_000,
    "QueryPerformanceCounter" | "RtlQueryPerformanceCounter" => {
        let (at, now) = (c.a(0)?, c.h.now() / 100);
        c.mem()?.put_u64(at, now)?;
        1
    },
    "QueryPerformanceFrequency" | "RtlQueryPerformanceFrequency" => {
        let at = c.a(0)?;
        c.mem()?.put_u64(at, 10_000_000)?;
        1
    },
    "GetSystemTimeAsFileTime" | "GetSystemTimePreciseAsFileTime" => {
        let (at, now) = (c.a(0)?, file_time(c.h.clock()));
        c.mem()?.put_u64(at, now)?;
        0
    },
    "GetSystemTime" | "GetLocalTime" => {
        let (at, now) = (c.a(0)?, c.h.clock() / 1_000_000);
        put_system_time(c, at, now)?;
        0
    },
    "FileTimeToSystemTime" => {
        let (from, to) = (c.a(0)?, c.a(1)?);
        let v = c.mem()?.u64(from)?;
        put_system_time(c, to, v.saturating_sub(file_time(0)) / 10_000)?;
        1
    },
    "SystemTimeToFileTime" => {
        let (from, to) = (c.a(0)?, c.a(1)?);
        let f = (0..8).map(|i| Ok(c.mem()?.u16(from + 2 * i)?.into())).collect::<Result<Vec<i64>>>()?;
        let days = crt::days_from(f[0], f[1], f[3]);
        let ms = ((days * 24 + f[4]) * 60 + f[5]) * 60_000 + f[6] * 1000 + f[7];
        c.mem()?.put_u64(to, (ms * 10_000 + file_time(0) as i64) as u64)?;
        1
    },
    "FileTimeToLocalFileTime" | "LocalFileTimeToFileTime" => {
        let (from, to) = (c.a(0)?, c.a(1)?);
        let v = c.mem()?.u64(from)?;
        c.mem()?.put_u64(to, v)?;
        1
    },
    "SystemTimeToTzSpecificLocalTime" | "TzSpecificLocalTimeToSystemTime" => {
        let (from, to) = (c.a(1)?, c.a(2)?);
        copy(c.mem()?, to, from, 16)?;
        1
    },
    "GetTimeZoneInformation" | "GetDynamicTimeZoneInformation" => {
        let at = c.a(0)?;
        c.mem()?.fill(at, 172, 0)?;
        c.put_wide(at + 4, "UTC")?;
        c.put_wide(at + 88, "UTC")?;
        0
    },

    // ── Files ────────────────────────────────────────────────────────────
    "CreateFileW" | "CreateFileA" => {
        let (path, access, how) = (c.either(name, 0)?, c.int(1)?, c.int(4)?);
        create_file(c, &path, access, how).map_err(no_handle)?
    },
    "CloseHandle" | "NtClose" => {
        let h = c.a(0)?;
        if (1 << 16..HEAP).contains(&h) || h >= PSEUDO_TOKEN {
            return Ok(Some(1));
        }
        c.close(fd_of(h))?;
        1
    },
    "DuplicateHandle" => {
        let (h, at, options) = (c.a(1)?, c.a(3)?, c.int(6)?);
        let object = c.object(h)?;
        if options & 1 != 0 {
            c.close(fd_of(h))?;
        }
        if at != 0 {
            let new = c.install(object)?;
            c.mem()?.put_u64(at, new)?;
        }
        1
    },
    "GetHandleInformation" => {
        let (h, at) = (c.a(0)?, c.a(1)?);
        c.object(h)?;
        c.mem()?.put_u32(at, 1)?;
        1
    },
    "GetStdHandle" => {
        let n = c.int(0)?.wrapping_neg().wrapping_sub(10);
        if n > 2 {
            return Err(Stop::Error(INVALID_HANDLE, FAILED));
        }
        match c.p()?.fds.contains_key(&(n as i32)) {
            true => handle(n as i32),
            false => 0,
        }
    },
    "SetStdHandle" => {
        let (n, h) = (c.int(0)?.wrapping_neg().wrapping_sub(10), c.a(1)?);
        let object = c.object(h)?;
        if n > 2 {
            return fail(INVALID_PARAMETER);
        }
        c.p()?.fds.insert(n as i32, files::Fd::new(object));
        1
    },
    "GetFileType" => {
        let h = c.a(0)?;
        match c.object(h)? {
            Object::File(_) => 1,
            Object::Reader(_) | Object::Writer(_) => 3,
            Object::Terminal | Object::Null => 2,
            _ => 0,
        }
    },
    "ReadFile" | "ReadFileEx" => {
        let (h, to, len, done, overlapped) = (c.a(0)?, c.a(1)?, c.int(2)?, c.a(3)?, c.a(4)?);
        let at = offset(c, overlapped)?;
        let object = c.object(h)?;
        let data = match read(c, &object, len as usize, at) {
            Err(Stop::Error(BROKEN_PIPE, _)) if done != 0 => {
                c.mem()?.put_u32(done, 0)?;
                return fail(BROKEN_PIPE);
            }
            data => data?,
        };
        c.mem()?.write(to, &data)?;
        if done != 0 {
            c.mem()?.put_u32(done, data.len() as u32)?;
        }
        if data.is_empty() && overlapped != 0 && len > 0 {
            return fail(38);
        }
        1
    },
    "WriteFile" | "WriteFileEx" => {
        let (h, from, len, done, overlapped) = (c.a(0)?, c.a(1)?, c.int(2)?, c.a(3)?, c.a(4)?);
        let at = offset(c, overlapped)?;
        let object = c.object(h)?;
        let data = c.mem()?.bytes(from, len.into())?;
        let n = write(c, &object, &data, at)?;
        if done != 0 {
            c.mem()?.put_u32(done, n as u32)?;
        }
        1
    },
    "NtReadFile" | "NtWriteFile" => {
        let (h, status, buffer, len, offset) = (c.a(0)?, c.a(4)?, c.a(5)?, c.int(6)?, c.a(7)?);
        let at = if offset == 0 { None } else { Some(c.mem()?.u64(offset)?).filter(|&o| o < 1 << 63) };
        let object = c.object(h)?;
        let result = if name == "NtReadFile" {
            read(c, &object, len as usize, at).and_then(|data| {
                c.mem()?.write(buffer, &data)?;
                Ok(data.len())
            })
        } else {
            let data = c.mem()?.bytes(buffer, len.into())?;
            write(c, &object, &data, at)
        };
        let (code, n) = match result {
            Ok(0) if len > 0 => (0xC000_0011, 0),
            Ok(n) => (0, n as u64),
            Err(Stop::Error(BROKEN_PIPE, _)) => (0xC000_014B, 0),
            Err(Stop::Error(..)) => (0xC000_0022, 0),
            Err(other) => return Err(other),
        };
        c.mem()?.put_u64(status, code)?;
        c.mem()?.put_u64(status + 8, n)?;
        code
    },
    "RtlNtStatusToDosError" => match c.int(0)? {
        0 => 0,
        0xC000_0011 => 38,
        0xC000_014B => BROKEN_PIPE,
        0xC000_0034 | 0xC000_000F => FILE_NOT_FOUND,
        0xC000_0008 => INVALID_HANDLE,
        _ => ACCESS_DENIED,
    }.into(),
    "GetOverlappedResult" => {
        let at = c.a(2)?;
        c.mem()?.put_u32(at, 0)?;
        1
    },
    "FlushFileBuffers" => {
        let h = c.a(0)?;
        if let Object::File(file) = c.object(h)? {
            let inode = file.lock().inode.clone();
            files::flush(c.h, &inode)?;
        }
        1
    },
    "SetFilePointer" | "SetFilePointerEx" => {
        let (h, by, out, from) = (c.a(0)?, c.a(1)?, c.a(2)?, c.int(3)?);
        let ex = name.ends_with("Ex");
        let by = match (ex, out) {
            (true, _) => by as i64,
            (false, 0) => i64::from(by as i32),
            (false, high) => (u64::from(c.mem()?.u32(high)?) << 32 | by & 0xFFFF_FFFF) as i64,
        };
        let Object::File(file) = c.object(h)? else { return fail(INVALID_FUNCTION) };
        let base = match from {
            0 => 0,
            1 => file.lock().at,
            _ => files::size_of(&file.lock()),
        };
        let at = (base as i64).checked_add(by).filter(|&a| a >= 0).ok_or(Stop::Error(131, if ex { 0 } else { 0xFFFF_FFFF }))? as u64;
        file.lock().at = at;
        match (ex, out) {
            (_, 0) => {}
            (true, _) => c.mem()?.put_u64(out, at)?,
            (false, _) => c.mem()?.put_u32(out, (at >> 32) as u32)?,
        }
        if ex { 1 } else {
            c.set_last_error(0);
            at & 0xFFFF_FFFF
        }
    },
    "SetEndOfFile" => {
        let h = c.a(0)?;
        let Object::File(file) = c.object(h)? else { return fail(INVALID_HANDLE) };
        let at = file.lock().at;
        files::resize(c.h, &file.lock(), at)?;
        1
    },
    "GetFileSizeEx" => {
        let (h, at) = (c.a(0)?, c.a(1)?);
        let Object::File(file) = c.object(h)? else { return fail(INVALID_FUNCTION) };
        let size = files::size_of(&file.lock());
        c.mem()?.put_u64(at, size)?;
        1
    },
    "GetFileSize" => {
        let (h, high) = (c.a(0)?, c.a(1)?);
        let Object::File(file) = c.object(h)? else { return Err(Stop::Error(INVALID_FUNCTION, 0xFFFF_FFFF)) };
        let size = files::size_of(&file.lock());
        if high != 0 {
            c.mem()?.put_u32(high, 0)?;
        }
        size
    },
    "GetFileAttributesW" | "GetFileAttributesA" => {
        let path = c.either(name, 0)?;
        match c.resolve(&path).and_then(|p| Ok(c.w.stat(c.h, c.pid, &p)?)) {
            Ok(stat) => attributes(stat).into(),
            Err(Stop::Error(code, _)) => return Err(Stop::Error(code, 0xFFFF_FFFF)),
            Err(other) => return Err(other),
        }
    },
    "GetFileAttributesExW" | "GetFileAttributesExA" => {
        let (path, at) = (c.either(name, 0)?, c.a(2)?);
        let path = c.resolve(&path)?;
        let stat = c.w.stat(c.h, c.pid, &path)?;
        let block = description(stat);
        c.mem()?.write(at, &block)?;
        1
    },
    "GetFileInformationByHandle" => {
        let (h, at) = (c.a(0)?, c.a(1)?);
        let stat = stat_handle(c, h)?;
        let mut block = description(stat)[..28].to_vec();
        for v in [1, 0, stat.size as u32, 1, (stat.id >> 32) as u32, stat.id as u32] {
            block.extend(u32::to_le_bytes(v));
        }
        c.mem()?.write(at, &block)?;
        1
    },
    "GetFileInformationByHandleEx" => {
        let (h, class, at, room) = (c.a(0)?, c.int(1)?, c.a(2)?, c.int(3)?);
        file_information(c, h, class, at, room)?
    },
    "SetFileInformationByHandle" => {
        let (h, class, at) = (c.a(0)?, c.int(1)?, c.a(2)?);
        let object = c.object(h)?;
        match (class, object) {
            // Disposition, plain and extended: delete it.
            (4 | 21, object) => {
                if c.mem()?.u8(at)? & 1 != 0 {
                    let (path, folder) = match object {
                        Object::File(f) => (f.lock().inode.lock().path.clone(), false),
                        Object::Folder(f) => (f.lock().path.clone(), true),
                        _ => return fail(INVALID_HANDLE),
                    };
                    c.w.remove(c.h, c.pid, &path, folder)?;
                }
            }
            (6, Object::File(f)) => {
                let size = c.mem()?.u64(at)?;
                files::resize(c.h, &f.lock(), size)?;
            }
            _ => {}
        }
        1
    },
    "GetFinalPathNameByHandleW" => {
        let (h, at, room) = (c.a(0)?, c.a(1)?, c.int(2)?);
        let path = match c.object(h)? {
            Object::File(f) => f.lock().inode.lock().path.clone(),
            Object::Folder(f) => f.lock().path.clone(),
            _ => return fail(INVALID_HANDLE),
        };
        c.give(true, at, room.into(), &format!("\\\\?\\{}", dos_path(&path)))?
    },
    "DeleteFileW" | "DeleteFileA" | "RemoveDirectoryW" | "RemoveDirectoryA" => {
        let path = c.either(name, 0)?;
        let path = c.resolve(&path)?;
        c.w.remove(c.h, c.pid, &path, name.starts_with("Remove"))?;
        1
    },
    "CreateDirectoryW" | "CreateDirectoryA" => {
        let path = c.either(name, 0)?;
        let path = c.resolve(&path)?;
        c.w.create_folder(c.h, c.pid, &path)?;
        1
    },
    "MoveFileW" | "MoveFileA" | "MoveFileExW" | "MoveFileExA" => {
        let (from, to) = (c.either(name, 0)?, c.either(name, 1)?);
        let replace = name.contains("Ex") && c.int(2)? & 1 != 0;
        let (from, to) = (c.resolve(&from)?, c.resolve(&to)?);
        if !replace && c.w.stat(c.h, c.pid, &to).is_ok() {
            return fail(ALREADY_EXISTS);
        }
        c.w.rename(c.h, c.pid, &from, &to)?;
        1
    },
    "CopyFileW" | "CopyFileA" | "CopyFileExW" => {
        let (from, to) = (c.either(name, 0)?, c.either(name, 1)?);
        let exclusive = c.int(if name.ends_with("ExW") { 5 } else { 2 })? & 1 != 0;
        let (from, to) = (c.resolve(&from)?, c.resolve(&to)?);
        let source = c.w.open(c.h, c.pid, &from, OpenMode { read: true, ..OpenMode::default() })?;
        let mode = OpenMode { write: true, create: true, truncate: true, exclusive, ..OpenMode::default() };
        let target = c.w.open(c.h, c.pid, &to, mode)?;
        loop {
            let data = read(c, &source, 1 << 16, None)?;
            if data.is_empty() {
                break;
            }
            write(c, &target, &data, None)?;
        }
        c.w.release(c.h, source)?;
        c.w.release(c.h, target)?;
        1
    },
    "CreateHardLinkW" | "CreateSymbolicLinkW" | "DeviceIoControl" | "NtCreateFile" | "NtOpenFile" | "NtSetInformationFile"
    | "NtQueryInformationFile" | "NtQueryDirectoryFile" | "ReadDirectoryChangesW" => return fail(NOT_SUPPORTED),
    "FindFirstFileW" | "FindFirstFileA" | "FindFirstFileExW" | "FindFirstFileExA" => {
        let (path, at) = (c.either(name, 0)?, c.a(if name.contains("Ex") { 2 } else { 1 })?);
        let list = matches(c, &path).map_err(no_handle)?;
        let folder = files::OpenFolder { path: String::new(), entries: list, next: 0 };
        let object = Object::Folder(Arc::new(Mutex::new(folder)));
        next_file(c, &object, at, name.ends_with('W')).map_err(|e| match e {
            Stop::Error(..) => Stop::Error(FILE_NOT_FOUND, FAILED),
            e => e,
        })?;
        c.install(object).map_err(no_handle)?
    },
    "FindNextFileW" | "FindNextFileA" => {
        let (h, at) = (c.a(0)?, c.a(1)?);
        let object = c.object(h)?;
        next_file(c, &object, at, name.ends_with('W'))?
    },
    "FindClose" => {
        let h = c.a(0)?;
        c.close(fd_of(h))?;
        1
    },
    "GetCurrentDirectoryW" | "GetCurrentDirectoryA" => {
        let (room, at) = (c.int(0)?, c.a(1)?);
        let path = dos_path(&c.p()?.cwd);
        c.give(name.ends_with('W'), at, room.into(), &path)?
    },
    "SetCurrentDirectoryW" | "SetCurrentDirectoryA" => {
        let path = c.either(name, 0)?;
        let path = c.resolve(&path)?;
        if !c.w.stat(c.h, c.pid, &path)?.folder {
            return fail(267);
        }
        c.p()?.cwd = path;
        1
    },
    "GetFullPathNameW" | "GetFullPathNameA" => {
        let (path, room, at, part) = (c.either(name, 0)?, c.int(1)?, c.a(2)?, c.a(3)?);
        let wide = name.ends_with('W');
        let path = c.full_path(&path);
        let n = c.give(wide, at, room.into(), &path)?;
        if part != 0 && n < room.into() {
            let start = path.rfind('\\').map_or(0, |i| i + 1);
            let start = if wide { 2 * path[..start].encode_utf16().count() } else { start } as u64;
            c.mem()?.put_u64(part, at + start)?;
        }
        n
    },
    "GetLongPathNameW" | "GetShortPathNameW" => {
        let (path, at, room) = (c.wide(0)?, c.a(1)?, c.int(2)?);
        c.give(true, at, room.into(), &path)?
    },
    "GetTempPathW" | "GetTempPathA" | "GetTempPath2W" => {
        let (room, at) = (c.int(0)?, c.a(1)?);
        let path = dos_path(&c.p()?.home) + "\\tmp\\";
        c.give(!name.ends_with('A'), at, room.into(), &path)?
    },
    "GetTempFileNameW" => {
        let (folder, prefix, at) = (c.wide(0)?, c.wide(1)?, c.a(3)?);
        let n = c.h.random() as u32 & 0xFFFF | 1;
        let path = format!("{}\\{prefix}{n:x}.tmp", folder.trim_end_matches('\\'));
        let real = c.resolve(&path)?;
        let file = c.w.open(c.h, c.pid, &real, OpenMode { write: true, create: true, ..OpenMode::default() })?;
        c.w.release(c.h, file)?;
        c.put_wide(at, &path)?;
        n.into()
    },
    "GetSystemDirectoryW" | "GetSystemDirectoryA" | "GetWindowsDirectoryW" | "GetWindowsDirectoryA" => {
        let (at, room) = (c.a(0)?, c.int(1)?);
        let path = if name.starts_with("GetSystem") { "C:\\Windows\\System32" } else { "C:\\Windows" };
        c.give(name.ends_with('W'), at, room.into(), path)?
    },
    "GetUserProfileDirectoryW" => {
        let (at, size) = (c.a(1)?, c.a(2)?);
        let (path, room) = (dos_path(&c.p()?.home), c.mem()?.u32(size)?);
        let n = c.give(true, at, room.into(), &path)?;
        c.mem()?.put_u32(size, n as u32 + u32::from(n < room.into()))?;
        (n < room.into()).into()
    },
    "GetLogicalDrives" => 4,
    "GetDriveTypeW" | "GetDriveTypeA" => 3,
    "GetDiskFreeSpaceExW" => {
        for i in 1..4 {
            let at = c.a(i)?;
            if at != 0 {
                c.mem()?.put_u64(at, 3 << 20)?;
            }
        }
        1
    },
    "GetVolumeInformationW" => {
        for (i, v) in [(3, 0x474F53), (4, 255), (5, 6)] {
            let at = c.a(i)?;
            if at != 0 {
                c.mem()?.put_u32(at, v)?;
            }
        }
        let (at, room) = (c.a(6)?, c.int(7)?);
        c.give(true, at, room.into(), "GOS")?;
        1
    },
    "QueryDosDeviceW" => return fail(FILE_NOT_FOUND),
    "CreatePipe" => {
        let (reader, writer) = files::pipe();
        let (a, b) = (c.a(0)?, c.a(1)?);
        let (r, w) = (c.install(Object::Reader(reader))?, c.install(Object::Writer(writer))?);
        c.mem()?.put_u64(a, r)?;
        c.mem()?.put_u64(b, w)?;
        1
    },
    "PeekNamedPipe" => {
        let (h, at) = (c.a(0)?, c.a(4)?);
        let Object::Reader(pipe) = c.object(h)? else { return fail(INVALID_FUNCTION) };
        if at != 0 {
            c.mem()?.put_u32(at, pipe.len() as u32)?;
        }
        1
    },

    // ── Console ──────────────────────────────────────────────────────────
    "GetConsoleMode" => {
        let (h, at) = (c.a(0)?, c.a(1)?);
        let Object::Terminal = c.object(h)? else { return fail(INVALID_HANDLE) };
        let flags = c.w.terminal(c.pid).map_or(0, |t| t.lflag);
        let input = [(ISIG, 1), (ICANON, 2), (ECHO, 4)].iter().filter(|(l, _)| flags & l != 0).fold(0x1F0, |a, (_, b)| a | b);
        c.mem()?.put_u32(at, if h == handle(0) { input } else { 7 })?;
        1
    },
    "SetConsoleMode" => {
        let (h, mode) = (c.a(0)?, c.int(1)?);
        let Object::Terminal = c.object(h)? else { return fail(INVALID_HANDLE) };
        if h == handle(0) {
            if let Some(t) = c.w.terminal(c.pid) {
                for (flag, bit) in [(ISIG, 1), (ICANON, 2), (ECHO, 4)] {
                    t.lflag = if mode & bit != 0 { t.lflag | flag } else { t.lflag & !flag };
                }
            }
        }
        1
    },
    "GetConsoleCP" | "GetConsoleOutputCP" | "GetACP" | "GetOEMCP" => 65001,
    "SetConsoleCP" | "SetConsoleOutputCP" | "AllocConsole" | "AttachConsole" | "FreeConsole" => 1,
    "GetConsoleWindow" => 0,
    "WriteConsoleW" | "WriteConsoleA" => {
        let (h, from, len, done) = (c.a(0)?, c.a(1)?, c.int(2)?, c.a(3)?);
        let object = c.object(h)?;
        let text = if name.ends_with('W') {
            String::from_utf16_lossy(&units(&c.mem()?.bytes(from, 2 * u64::from(len))?)).into_bytes()
        } else {
            c.mem()?.bytes(from, len.into())?
        };
        write(c, &object, &text, None)?;
        if done != 0 {
            c.mem()?.put_u32(done, len)?;
        }
        1
    },
    "ReadConsoleW" => {
        let (to, room, done) = (c.a(1)?, c.int(2)?, c.a(3)?);
        if c.state()?.typed.is_empty() {
            let data = read(c, &Object::Terminal, 1 << 16, None)?;
            c.state()?.typed = String::from_utf8_lossy(&data).encode_utf16().collect();
        }
        let typed = &mut c.state()?.typed;
        let n = typed.len().min(room as usize);
        let bytes: Vec<u8> = typed.drain(..n).flat_map(u16::to_le_bytes).collect();
        c.mem()?.write(to, &bytes)?;
        c.mem()?.put_u32(done, n as u32)?;
        1
    },
    "ReadConsoleA" => {
        let (to, room, done) = (c.a(1)?, c.int(2)?, c.a(3)?);
        let data = read(c, &Object::Terminal, room as usize, None)?;
        c.mem()?.write(to, &data)?;
        c.mem()?.put_u32(done, data.len() as u32)?;
        1
    },
    "GetNumberOfConsoleInputEvents" => {
        let at = c.a(1)?;
        let n = c.w.terminal(c.pid).is_some_and(|t| t.readable());
        c.mem()?.put_u32(at, n.into())?;
        1
    },
    "ReadConsoleInputW" | "ReadConsoleInputA" => {
        let (to, room, done) = (c.a(1)?, c.int(2)?, c.a(3)?);
        let Some(keys) = c.w.terminal(c.pid).ok_or(Stop::Kept)?.read(room as usize * 4) else { return Err(Stop::Wait(None)) };
        let text = String::from_utf8_lossy(&keys).into_owned();
        let mut n = 0;
        for unit in text.encode_utf16().take(room as usize) {
            // A key-down event.
            let key = match unit {
                10 | 13 => 13,
                127 | 8 => 8,
                u => u,
            };
            let at = to + 20 * n;
            let mem = c.mem()?;
            mem.fill(at, 20, 0)?;
            mem.put_u16(at, 1)?;
            mem.put_u32(at + 4, 1)?;
            mem.put_u16(at + 8, 1)?;
            mem.put_u16(at + 10, if key < 128 { u16::from((key as u8).to_ascii_uppercase()) } else { 0 })?;
            mem.put_u16(at + 14, key)?;
            n += 1;
        }
        c.mem()?.put_u32(done, n as u32)?;
        1
    },
    "PeekConsoleInputW" | "PeekConsoleInputA" => {
        let at = c.a(3)?;
        c.mem()?.put_u32(at, 0)?;
        1
    },
    "SetConsoleTextAttribute" => {
        let attribute = c.int(1)?;
        if let Some(t) = c.w.terminal(c.pid) {
            t.screen.set_attribute(attribute as u8);
        }
        1
    },
    "GetConsoleScreenBufferInfo" | "GetConsoleScreenBufferInfoEx" => {
        let (h, at) = (c.a(0)?, c.a(1)?);
        let Object::Terminal = c.object(h)? else { return fail(INVALID_HANDLE) };
        let Some(t) = c.w.terminal(c.pid) else { return fail(INVALID_HANDLE) };
        let ((row, col), attribute) = (t.screen.position(), t.screen.attribute());
        let (cols, rows) = (crate::COLS as u16, crate::ROWS as u16);
        let at = if name.ends_with("Ex") { at + 4 } else { at };
        for (i, v) in [cols, rows, col as u16, row as u16, attribute.into(), 0, 0, cols - 1, rows - 1, cols, rows].into_iter().enumerate() {
            c.mem()?.put_u16(at + 2 * i as u64, v)?;
        }
        1
    },
    "SetConsoleCursorPosition" => {
        let v = c.int(1)?;
        if let Some(t) = c.w.terminal(c.pid) {
            t.write(format!("\x1B[{};{}H", (v >> 16) + 1, (v & 0xFFFF) + 1).as_bytes());
        }
        1
    },
    "GetConsoleCursorInfo" => {
        let at = c.a(1)?;
        c.mem()?.put_u32(at, 25)?;
        c.mem()?.put_u32(at + 4, 1)?;
        1
    },
    "FillConsoleOutputCharacterW" | "FillConsoleOutputCharacterA" | "FillConsoleOutputAttribute" => {
        let (what, len, at, done) = (c.int(1)?, c.int(2)?.min(4000), c.int(3)?, c.a(4)?);
        if !name.ends_with("Attribute") {
            let (ch, row, col) = (char::from_u32(what & 0xFFFF).unwrap_or(' '), at >> 16, at & 0xFFFF);
            let text: String = core::iter::repeat_n(ch, len as usize).collect();
            if let Some(t) = c.w.terminal(c.pid) {
                t.write(format!("\x1B7\x1B[{};{}H", row + 1, col + 1).as_bytes());
                // The last cell would scroll.
                let room = (crate::COLS * crate::ROWS).saturating_sub(row as usize * crate::COLS + col as usize + 1);
                t.write(text.chars().take(room).collect::<String>().as_bytes());
                t.write(b"\x1B8");
            }
        }
        c.mem()?.put_u32(done, len)?;
        1
    },
    "SetConsoleTitleW" | "SetConsoleTitleA" => {
        let text = c.either(name, 0)?;
        if let Some(t) = c.w.terminal(c.pid) {
            t.screen.title = Some(text.chars().take(100).collect());
        }
        1
    },
    "GetConsoleTitleW" => {
        let (at, room) = (c.a(0)?, c.int(1)?);
        let title = c.w.terminal(c.pid).and_then(|t| t.screen.title.clone()).unwrap_or_default();
        c.give(true, at, room.into(), &title)?
    },
    "MessageBoxW" | "MessageBoxA" => {
        let (text, title) = (c.either(name, 1)?, if c.a(2)? == 0 { String::new() } else { c.either(name, 2)? });
        let session = c.p()?.session;
        c.w.report(session, &format!("[{title}] {text}"));
        1
    },

    // ── Text ─────────────────────────────────────────────────────────────
    "MultiByteToWideChar" => {
        let (from, len, to, room) = (c.a(2)?, c.int(3)? as i32, c.a(4)?, c.int(5)?);
        let mut bytes = if len < 0 { c.mem()?.cstr(from)? } else { c.mem()?.bytes(from, len as u64)? };
        if len < 0 {
            bytes.push(0);
        }
        let units: Vec<u16> = String::from_utf8_lossy(&bytes).encode_utf16().collect();
        if room > 0 {
            if units.len() > room as usize {
                return fail(INSUFFICIENT_BUFFER);
            }
            let bytes: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
            c.mem()?.write(to, &bytes)?;
        }
        units.len() as u64
    },
    "WideCharToMultiByte" => {
        let (from, len, to, room) = (c.a(2)?, c.int(3)? as i32, c.a(4)?, c.int(5)?);
        let mut text = if len < 0 { c.mem()?.wide(from)? } else { units(&c.mem()?.bytes(from, 2 * len as u64)?) };
        if len < 0 {
            text.push(0);
        }
        let bytes = String::from_utf16_lossy(&text).into_bytes();
        if room > 0 {
            if bytes.len() > room as usize {
                return fail(INSUFFICIENT_BUFFER);
            }
            c.mem()?.write(to, &bytes)?;
        }
        bytes.len() as u64
    },
    "GetCPInfo" | "GetCPInfoExW" => {
        let at = c.a(1)?;
        c.mem()?.fill(at, 20, 0)?;
        c.mem()?.put_u32(at, 4)?;
        c.mem()?.put_u16(at + 4, 63)?;
        1
    },
    "IsValidCodePage" | "IsValidLocale" => 1,
    "IsDBCSLeadByte" | "IsDBCSLeadByteEx" => 0,
    "GetStringTypeW" => {
        let (from, len, to) = (c.a(1)?, c.int(2)? as i32, c.a(3)?);
        let text = if len < 0 { c.mem()?.wide(from)? } else { units(&c.mem()?.bytes(from, 2 * len as u64)?) };
        let bytes: Vec<u8> = text.iter().flat_map(|&u| crt::character_type(char::from_u32(u.into()).unwrap_or('\0')).to_le_bytes()).collect();
        c.mem()?.write(to, &bytes)?;
        1
    },
    "LCMapStringW" | "LCMapStringEx" => {
        let (flags, from, len, to, room) = (c.int(1)?, c.a(2)?, c.int(3)? as i32, c.a(4)?, c.int(5)?);
        let mut text = if len < 0 { c.mem()?.wide(from)? } else { units(&c.mem()?.bytes(from, 2 * len as u64)?) };
        if len < 0 {
            text.push(0);
        }
        for u in &mut text {
            *u = crt::change_case(*u, flags & 0x200 != 0, flags & 0x100 != 0);
        }
        if room > 0 {
            if text.len() > room as usize {
                return fail(INSUFFICIENT_BUFFER);
            }
            let bytes: Vec<u8> = text.iter().flat_map(|u| u.to_le_bytes()).collect();
            c.mem()?.write(to, &bytes)?;
        }
        text.len() as u64
    },
    "CompareStringOrdinal" | "CompareStringW" | "CompareStringEx" => {
        let i = if name == "CompareStringOrdinal" { 0 } else { 2 };
        let mut sides = [(i, i + 1), (i + 2, i + 3)].map(|(at, len)| -> Result<Vec<u16>> {
            let (at, len) = (c.a(at)?, c.int(len)? as i32);
            Ok(if len < 0 { c.mem()?.wide(at)? } else { units(&c.mem()?.bytes(at, 2 * len as u64)?) })
        });
        let fold = if i == 0 { c.int(4)? != 0 } else { c.int(1)? & 1 != 0 };
        for side in &mut sides {
            if let (true, Ok(side)) = (fold, side) {
                side.iter_mut().for_each(|u| *u = crt::change_case(*u, true, false));
            }
        }
        let [a, b] = sides;
        2 + (a?.cmp(&b?) as i64) as u64
    },
    "GetUserDefaultLCID" | "GetThreadLocale" | "GetSystemDefaultLCID" | "GetUserDefaultLangID" | "GetUserDefaultUILanguage"
    | "GetSystemDefaultUILanguage" | "GetSystemDefaultLangID" => 0x409,
    "GetUserDefaultLocaleName" | "GetSystemDefaultLocaleName" => {
        let (at, room) = (c.a(0)?, c.int(1)?);
        c.give(true, at, room.into(), "en-US")? + 1
    },
    "GetLocaleInfoW" | "GetLocaleInfoA" | "GetLocaleInfoEx" => {
        let (what, at, room) = (c.int(1)? & 0xFFFF, c.a(2)?, c.int(3)?);
        let text = match what {
            0x0E => ".",
            0x0F => ",",
            0x59 => "en",
            0x5A => "US",
            0x1004 | 0x0B => "65001",
            _ => "",
        };
        c.give(!name.ends_with('A'), at, room.into(), text)? + 1
    },
    "lstrlenW" => {
        let at = c.a(0)?;
        if at == 0 { 0 } else { c.mem()?.wide(at)?.len() as u64 }
    },
    "lstrlenA" => {
        let at = c.a(0)?;
        if at == 0 { 0 } else { c.mem()?.cstr(at)?.len() as u64 }
    },
    "lstrcpyW" | "lstrcatW" => {
        let (to, text) = (c.a(0)?, c.wide(1)?);
        let skip = if name == "lstrcatW" { c.mem()?.wide(to)?.len() as u64 } else { 0 };
        c.put_wide(to + 2 * skip, &text)?;
        to
    },
    "lstrcmpiW" | "lstrcmpW" => {
        let (a, b) = (c.wide(0)?, c.wide(1)?);
        let order = if name == "lstrcmpW" { a.cmp(&b) } else { a.to_lowercase().cmp(&b.to_lowercase()) };
        order as i64 as u64 & 0xFFFF_FFFF
    },
    "FormatMessageW" | "FormatMessageA" => {
        let (flags, source, code, to, room) = (c.int(0)?, c.a(1)?, c.int(2)?, c.a(4)?, c.int(5)?);
        let wide = name.ends_with('W');
        let text = if flags & 0x400 != 0 {
            if wide { c.mem()?.wide_string(source)? } else { c.mem()?.string(source)? }
        } else {
            message(code).ok_or(Stop::Error(317, 0))?.to_string() + "\r\n"
        };
        if flags & 0x100 == 0 {
            let n = c.give(wide, to, room.into(), &text)?;
            return Ok(Some(if n < room.into() { n } else { 0 }));
        }
        let at = if wide { c.p()?.place_wide(&text) } else { c.p()?.place(text.as_bytes()) };
        c.mem()?.put_u64(to, at.ok_or(Stop::Error(NOT_ENOUGH_MEMORY, 0))?)?;
        if wide { text.encode_utf16().count() as u64 } else { text.len() as u64 }
    },
    "CommandLineToArgvW" => {
        let (line, count) = (c.wide(0)?, c.a(1)?);
        let args = split(&line);
        let list = c.p()?.place_list(&args).ok_or(Stop::Error(NOT_ENOUGH_MEMORY, 0))?.1;
        c.mem()?.put_u32(count, args.len() as u32)?;
        list
    },
    "RtlInitUnicodeString" => {
        let (at, text) = (c.a(0)?, c.a(1)?);
        let len = if text == 0 { 0 } else { 2 * c.mem()?.wide(text)?.len() as u32 };
        c.mem()?.put_u32(at, len | (len + 2) << 16)?;
        c.mem()?.put_u64(at + 8, text)?;
        0
    },

    // ── Randomness, registry, network ────────────────────────────────────
    "ProcessPrng" | "SystemFunction036" => {
        let (at, len) = (c.a(0)?, c.a(1)?);
        random(c, at, len)?;
        1
    },
    "BCryptGenRandom" => {
        let (at, len) = (c.a(1)?, c.int(2)?);
        random(c, at, len.into())?;
        0
    },
    "BCryptOpenAlgorithmProvider" | "BCryptCloseAlgorithmProvider" => 0,
    "CryptAcquireContextW" | "CryptAcquireContextA" => {
        let at = c.a(0)?;
        c.mem()?.put_u64(at, 1)?;
        1
    },
    "CryptGenRandom" => {
        let (len, at) = (c.int(1)?, c.a(2)?);
        random(c, at, len.into())?;
        1
    },
    "CryptReleaseContext" => 1,
    "RegOpenKeyExW" | "RegOpenKeyExA" | "RegQueryValueExW" | "RegQueryValueExA" | "RegCreateKeyExW" | "RegSetValueExW"
    | "RegEnumKeyExW" | "RegEnumValueW" | "RegGetValueW" => FILE_NOT_FOUND.into(),
    "RegCloseKey" => 0,
    // There is no network in the sandbox.
    "WSAStartup" => {
        let at = c.a(1)?;
        c.mem()?.fill(at, 400, 0)?;
        c.mem()?.put_u32(at, 0x0202_0202)?;
        0
    },
    "WSACleanup" | "WSASetLastError" => 0,
    "WSAGetLastError" => 10047,
    "socket" | "WSASocketW" | "WSASocketA" | "accept" => FAILED,
    "bind" | "closesocket" | "connect" | "getpeername" | "getsockname" | "getsockopt" | "ioctlsocket" | "listen" | "recv"
    | "recvfrom" | "select" | "send" | "sendto" | "setsockopt" | "shutdown" | "WSARecv" | "WSASend" | "WSAIoctl" | "WSAPoll"
    | "WSADuplicateSocketW" | "gethostname" | "WSAEnumProtocolsW" => 0xFFFF_FFFF,
    "getaddrinfo" | "GetAddrInfoW" => 11001,
    "freeaddrinfo" | "FreeAddrInfoW" => 0,
    "CreateToolhelp32Snapshot" => return Err(Stop::Error(ACCESS_DENIED, FAILED)),
    "Module32FirstW" | "Module32NextW" | "Process32FirstW" | "Process32NextW" => return fail(NO_MORE_FILES),
}

// ── Helpers ──────────────────────────────────────────────────────────────

fn exit_code(status: i64) -> u32 {
    if status & 0x7F != 0 { 128 + (status & 0x7F) as u32 } else { (status >> 8) as u32 }
}

fn no_handle(e: Stop) -> Stop {
    match e {
        Stop::Error(code, _) => Stop::Error(code, FAILED),
        e => e,
    }
}

pub fn units(bytes: &[u8]) -> Vec<u16> {
    bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect()
}

fn file_part(path: &str) -> String {
    let name = path.rsplit(['\\', '/']).next().unwrap_or("").to_lowercase();
    if name.contains('.') { name } else { name + ".dll" }
}

type C<'a, 'b, S, H> = &'a mut Api<'b, S, H>;

pub fn free<S: Space, H: Host<Space = S>>(c: C<S, H>, at: u64) -> Result<u64> {
    if at == 0 {
        return Ok(1);
    }
    let p = c.p()?;
    p.win.heap.free(&mut p.mem, at).map(|()| 1).ok_or(Stop::Error(INVALID_PARAMETER, 0))
}

pub fn random<S: Space, H: Host<Space = S>>(c: C<S, H>, at: u64, len: u64) -> Result<()> {
    let bytes: Vec<u8> = (0..len.min(1 << 16)).map(|_| c.h.random() as u8).collect();
    Ok(c.mem()?.write(at, &bytes)?)
}

pub fn variable_named<S: Space, H: Host<Space = S>>(c: C<S, H>, key: &str) -> Result<Option<String>> {
    Ok(c.state()?.env.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.clone()))
}

pub fn set_variable<S: Space, H: Host<Space = S>>(c: C<S, H>, key: &str, v: Option<String>) -> Result<()> {
    let env = &mut c.state()?.env;
    env.retain(|(k, _)| !k.eq_ignore_ascii_case(key));
    if let Some(v) = v {
        if env.len() > 1000 {
            return fail(NOT_ENOUGH_MEMORY);
        }
        env.push((key.into(), v));
    }
    Ok(())
}

fn module_named<S: Space, H: Host<Space = S>>(c: C<S, H>, name: &str) -> Result<Option<u64>> {
    let name = file_part(name);
    Ok(c.state()?.modules.iter().find(|m| m.name == name).map(|m| m.base).or(library(&name)))
}

fn access_of(protection: u32) -> u8 {
    match protection & 0xFF {
        0x02 => READ,
        0x04 | 0x08 => READ | WRITE,
        0x10 => EXEC,
        0x20 => READ | EXEC,
        0x40 | 0x80 => READ | WRITE | EXEC,
        _ => 0,
    }
}

fn protection(access: u8) -> u32 {
    match (access & EXEC != 0, access & WRITE != 0, access & READ != 0) {
        (false, true, _) => 0x04,
        (false, false, true) => 0x02,
        (true, true, _) => 0x40,
        (true, false, true) => 0x20,
        (true, false, false) => 0x10,
        _ => 0x01,
    }
}

fn virtual_alloc<S: Space, H: Host<Space = S>>(c: C<S, H>, at: u64, len: u64, kind: u32, access: u32) -> Result<u64> {
    const COMMIT: u32 = 0x1000;
    const RESERVE: u32 = 0x2000;
    let p = c.p()?;
    let page = at & !(PAGE - 1);
    let len = (at - page).checked_add(len).and_then(|l| l.checked_next_multiple_of(PAGE)).filter(|&l| l > 0);
    let Some(len) = len else { return fail(INVALID_PARAMETER) };
    let commit = if kind & COMMIT != 0 { access_of(access) } else { 0 };
    if kind & RESERVE == 0 && at != 0 {
        if kind & COMMIT == 0 {
            return Ok(at); // MEM_RESET and the like
        }
        return match p.mem.protect(page, len, commit) {
            Some(()) => Ok(page),
            None => fail(487),
        };
    }
    let start = if at == 0 {
        p.mem.find(len, 0x1_0000).ok_or(Stop::Error(NOT_ENOUGH_MEMORY, 0))?
    } else {
        let start = page & !0xFFFF;
        if !p.mem.is_free(start, len + (page - start)) {
            return fail(487);
        }
        start
    };
    let len = len + if at == 0 { 0 } else { page - start };
    p.mem.map(start, len, commit).ok_or(Stop::Error(NOT_ENOUGH_MEMORY, 0))?;
    p.win.regions.insert(start, len);
    Ok(start)
}

fn thread_of<S: Space, H: Host<Space = S>>(c: C<S, H>, h: u64) -> Result<Tid> {
    match c.object(h)? {
        Object::Thread(tid, _) => Ok(tid),
        _ => fail(INVALID_HANDLE),
    }
}

fn event_of<S: Space, H: Host<Space = S>>(c: C<S, H>, h: u64) -> Result<Arc<Mutex<Event>>> {
    match c.object(h)? {
        Object::Event(e) => Ok(e),
        _ => fail(INVALID_HANDLE),
    }
}

/// Is this object signalled?  With `take`, use the signal up.
fn signalled<S: Space, H: Host<Space = S>>(c: C<S, H>, object: &Object, take: bool, alarm: &mut u64) -> bool {
    match object {
        Object::Event(e) => {
            let mut e = e.lock();
            let set = e.count > 0;
            if set && take && !e.manual {
                e.count -= 1;
            }
            set
        }
        Object::Timer(t) => {
            let mut t = t.lock();
            let set = c.h.now() >= t.max;
            *alarm = (*alarm).min(t.max);
            if set && take && !t.manual {
                t.max = u64::MAX;
            }
            set
        }
        Object::Mutex(m) => {
            let mut m = m.lock();
            // A thread that ended gives up what it owned.
            let free = m.task == 0 || m.task == c.tid || !c.w.tasks.contains_key(&m.task);
            if free && take {
                m.depth = if m.task == c.tid { m.depth + 1 } else { 1 };
                m.task = c.tid;
            }
            free
        }
        Object::Thread(_, exit) => exit.lock().is_some(),
        Object::Process(pid) => c.w.procs.get(pid).is_none_or(|p| p.status.is_some()),
        Object::Terminal => c.w.terminal(c.pid).is_some_and(|t| t.readable()),
        _ => true,
    }
}

fn wait_for<S: Space, H: Host<Space = S>>(c: C<S, H>, handles: &[u64], all: bool, ms: u32) -> Result<u64> {
    let objects = handles.iter().map(|&h| c.object(h)).collect::<Result<Vec<_>>>().map_err(|e| match e {
        Stop::Error(code, _) => Stop::Error(code, 0xFFFF_FFFF),
        e => e,
    })?;
    let mut alarm = u64::MAX;
    let set: Vec<bool> = objects.iter().map(|o| signalled(c, o, false, &mut alarm)).collect();
    if all && set.iter().all(|&s| s) {
        for o in &objects {
            signalled(c, o, true, &mut alarm);
        }
        return Ok(0);
    }
    if let Some(i) = set.iter().position(|&s| s).filter(|_| !all) {
        signalled(c, &objects[i], true, &mut alarm);
        return Ok(i as u64);
    }
    if alarm == u64::MAX {
        c.wait_ms(ms)?;
        return Ok(WAIT_TIMEOUT);
    }
    // A timer ends the wait early; the deadline of the wait itself is only
    // known on the first try, so it is remembered in the thread.
    let now = c.h.now();
    let deadline = if ms == FOREVER { u64::MAX } else { now.saturating_add(u64::from(ms) * 1_000_000) };
    let thread = c.thread()?;
    let deadline = *thread.deadline.get_or_insert(deadline);
    if now >= deadline {
        return Ok(WAIT_TIMEOUT);
    }
    Err(Stop::Wait(Some(alarm.min(deadline))))
}

fn release_object<S: Space, H: Host<Space = S>>(c: C<S, H>, h: u64) -> Result<u64> {
    match c.object(h)? {
        Object::Event(e) => {
            let mut e = e.lock();
            e.count = (e.count + 1).min(e.max);
        }
        Object::Mutex(m) => {
            let mut m = m.lock();
            if m.task != c.tid {
                return fail(288);
            }
            m.depth -= 1;
            if m.depth == 0 {
                m.task = 0;
            }
        }
        _ => return fail(INVALID_HANDLE),
    }
    c.w.events += 1;
    Ok(1)
}

fn enter_section<S: Space, H: Host<Space = S>>(c: C<S, H>, at: u64) -> Result<bool> {
    let tid = c.tid;
    let mem = c.mem()?;
    let owner = mem.u64(at + 16)?;
    if owner != 0 && owner != tid.into() {
        return Ok(false);
    }
    let depth = mem.u32(at + 12)?;
    mem.put_u64(at + 16, tid.into())?;
    mem.put_u32(at + 12, depth + 1)?;
    mem.put_u32(at + 8, u32::MAX - 1)?;
    Ok(true)
}

fn leave_section<S: Space, H: Host<Space = S>>(c: C<S, H>, at: u64) -> Result<()> {
    let mem = c.mem()?;
    let depth = mem.u32(at + 12)?.saturating_sub(1);
    mem.put_u32(at + 12, depth)?;
    if depth == 0 {
        mem.put_u64(at + 16, 0)?;
        mem.put_u32(at + 8, u32::MAX)?;
        c.w.events += 1;
    }
    Ok(())
}

const EXCLUSIVE: u64 = 1 << 63;

fn take_srw<S: Space, H: Host<Space = S>>(c: C<S, H>, at: u64, shared: bool) -> Result<bool> {
    let v = c.mem()?.u64(at)?;
    if v == EXCLUSIVE || !shared && v != 0 {
        return Ok(false);
    }
    c.mem()?.put_u64(at, if shared { v + 1 } else { EXCLUSIVE })?;
    Ok(true)
}

fn drop_srw<S: Space, H: Host<Space = S>>(c: C<S, H>, at: u64) -> Result<()> {
    let v = c.mem()?.u64(at)?;
    c.mem()?.put_u64(at, if v == EXCLUSIVE { 0 } else { v.saturating_sub(1) })?;
    c.w.events += 1;
    Ok(())
}

fn set_sleep<S: Space, H: Host<Space = S>>(c: C<S, H>, at: u64) -> Result<()> {
    c.w.tasks.get_mut(&c.tid).ok_or(Stop::Kept)?.futex = at;
    Ok(())
}

fn sleeps<S: Space, H: Host<Space = S>>(c: C<S, H>) -> Result<bool> {
    Ok(c.w.tasks.get(&c.tid).ok_or(Stop::Kept)?.futex != 0)
}

fn put_system_time<S: Space, H: Host<Space = S>>(c: C<S, H>, at: u64, ms: u64) -> Result<()> {
    let t = crt::Date::of((ms / 1000) as i64);
    let fields = [t.year, t.month, t.weekday, t.day, t.hour, t.minute, t.second, (ms % 1000) as i64];
    for (i, v) in fields.into_iter().enumerate() {
        c.mem()?.put_u16(at + 2 * i as u64, v as u16)?;
    }
    Ok(())
}

fn offset<S: Space, H: Host<Space = S>>(c: C<S, H>, overlapped: u64) -> Result<Option<u64>> {
    if overlapped == 0 { Ok(None) } else { Ok(Some(c.mem()?.u64(overlapped + 16)?)) }
}

/// Read as Windows programs expect it: typed lines end with `\r\n`.
pub fn read<S: Space, H: Host<Space = S>>(c: C<S, H>, object: &Object, max: usize, at: Option<u64>) -> Result<Vec<u8>> {
    let terminal = matches!(object, Object::Terminal);
    // Output that is still buffered belongs before the question.
    if terminal {
        crt::flush_all(c)?;
    }
    let room = if terminal && max > 1 { max - 1 } else { max };
    match c.w.read_from(c.h, c.pid, object, room, at) {
        Ok(mut data) => {
            if terminal && data.last() == Some(&b'\n') && data.len() < max && c.w.terminal(c.pid).is_some_and(|t| t.lflag & ICANON != 0) {
                data.pop();
                data.extend(b"\r\n");
            }
            if data.is_empty() && max > 0 && matches!(object, Object::Reader(_)) {
                return fail(BROKEN_PIPE);
            }
            Ok(data)
        }
        Err(e) => Err(io_error(e)),
    }
}

pub fn write<S: Space, H: Host<Space = S>>(c: C<S, H>, object: &Object, mut data: &[u8], at: Option<u64>) -> Result<usize> {
    let all = data.len();
    // A pipe may take only a part; Windows programs expect all or nothing.
    let done = &mut 0;
    if matches!(object, Object::Writer(_)) {
        *done = c.thread()?.written.min(all);
        data = &data[*done..];
    }
    loop {
        match c.w.write_to(c.h, c.pid, object, data, at) {
            Ok(n) => {
                *done += n;
                data = &data[n..];
                if data.is_empty() {
                    c.thread()?.written = 0;
                    return Ok(all);
                }
            }
            Err(e) => {
                c.thread()?.written = if e == IoError::Wait { *done } else { 0 };
                return Err(io_error(e));
            }
        }
    }
}

fn io_error(e: IoError) -> Stop {
    match e {
        IoError::Wait => Stop::Wait(None),
        IoError::Broken => Stop::Error(BROKEN_PIPE, 0),
        IoError::Unsuited => Stop::Error(ACCESS_DENIED, 0),
        IoError::File(e) => e.into(),
    }
}

fn create_file<S: Space, H: Host<Space = S>>(c: C<S, H>, path: &str, access: u32, how: u32) -> Result<u64> {
    const READS: u32 = 0x8000_0000 | 0x1000_0000 | 1;
    const WRITES: u32 = 0x4000_0000 | 0x1000_0000 | 2;
    let path = c.resolve(path)?;
    let exists = c.w.stat(c.h, c.pid, &path).is_ok();
    let write = access & (WRITES | 4) != 0;
    let mode = OpenMode {
        read: access & READS != 0,
        write,
        append: access & 4 != 0 && access & WRITES == 0,
        create: matches!(how, 1 | 2 | 4),
        exclusive: how == 1,
        truncate: matches!(how, 2 | 5),
    };
    let object = c.w.open(c.h, c.pid, &path, mode).map_err(|e| match e {
        files::FileError::Exists => Stop::Error(80, 0),
        e => e.into(),
    })?;
    if exists && matches!(how, 2 | 4) {
        c.set_last_error(ALREADY_EXISTS);
    } else {
        c.set_last_error(0);
    }
    c.install(object)
}

fn attributes(stat: Stat) -> u32 {
    if stat.folder { 0x10 } else { 0x80 }
}

/// Attributes, three times, size: the start of several structures.
fn description(stat: Stat) -> Vec<u8> {
    let mut out = attributes(stat).to_le_bytes().to_vec();
    let time = file_time(stat.time * 1_000_000_000);
    for _ in 0..3 {
        out.extend(time.to_le_bytes());
    }
    out.extend(((stat.size >> 32) as u32).to_le_bytes());
    out.extend((stat.size as u32).to_le_bytes());
    out
}

fn stat_handle<S: Space, H: Host<Space = S>>(c: C<S, H>, h: u64) -> Result<Stat> {
    Ok(match c.object(h)? {
        Object::File(f) => {
            let size = files::size_of(&f.lock());
            let path = f.lock().inode.lock().path.clone();
            Stat { size, folder: false, ..c.h.stat(&path).unwrap_or_default() }
        }
        Object::Folder(f) => {
            let path = f.lock().path.clone();
            c.w.stat(c.h, c.pid, &path)?
        }
        _ => return fail(INVALID_FUNCTION),
    })
}

fn file_information<S: Space, H: Host<Space = S>>(c: C<S, H>, h: u64, class: u32, at: u64, room: u32) -> Result<u64> {
    let mut out = Vec::new();
    match class {
        // Basic
        0 => {
            let stat = stat_handle(c, h)?;
            for _ in 0..4 {
                out.extend(file_time(stat.time * 1_000_000_000).to_le_bytes());
            }
            out.extend(u64::from(attributes(stat)).to_le_bytes());
        }
        // Standard
        1 => {
            let stat = stat_handle(c, h)?;
            out.extend(stat.size.to_le_bytes());
            out.extend(stat.size.to_le_bytes());
            out.extend(1u32.to_le_bytes());
            out.extend([0, stat.folder.into(), 0, 0]);
        }
        // Attributes and reparse tag
        9 => out.extend(u64::from(attributes(stat_handle(c, h)?)).to_le_bytes()),
        // Identity
        18 => {
            out.extend(1u64.to_le_bytes());
            out.extend(stat_handle(c, h)?.id.to_le_bytes());
            out.extend([0; 8]);
        }
        // Folder content, with file numbers (10, 11) or without (14, 15)
        10 | 11 | 14 | 15 => {
            let Object::Folder(folder) = c.object(h)? else { return fail(267) };
            let mut folder = folder.lock();
            if matches!(class, 11 | 15) {
                folder.next = 0;
            }
            let mut last = 0;
            loop {
                let (name, stat) = match folder.next {
                    0 => (".", Stat { folder: true, ..Stat::default() }),
                    1 => ("..", Stat { folder: true, ..Stat::default() }),
                    i => match folder.entries.get(i - 2) {
                        Some((n, s)) => (n.as_str(), *s),
                        None => break,
                    },
                };
                let units: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
                let head = if class < 14 { 104 } else { 68 };
                let start = out.len().next_multiple_of(8);
                if start + head + units.len() > room as usize {
                    break;
                }
                out.resize(start + head, 0);
                if start > 0 {
                    out[last..last + 4].copy_from_slice(&((start - last) as u32).to_le_bytes());
                }
                let mut put = |at: usize, v: u64, len: usize| out[start + at..start + at + len].copy_from_slice(&v.to_le_bytes()[..len]);
                for i in 0..4 {
                    put(8 + 8 * i, file_time(stat.time * 1_000_000_000), 8);
                }
                put(40, stat.size, 8);
                put(48, stat.size, 8);
                put(56, attributes(stat).into(), 4);
                put(60, units.len() as u64, 4);
                if class < 14 {
                    put(96, stat.id, 8);
                }
                out.extend(units);
                last = start;
                folder.next += 1;
            }
            if out.is_empty() {
                return fail(NO_MORE_FILES);
            }
        }
        _ => return fail(INVALID_PARAMETER),
    }
    if out.len() > room as usize {
        return fail(24);
    }
    c.mem()?.write(at, &out)?;
    Ok(1)
}

fn wildcard(pattern: &[char], name: &[char]) -> bool {
    match (pattern.first(), name.first()) {
        (None, None) => true,
        (Some('*'), _) => wildcard(&pattern[1..], name) || !name.is_empty() && wildcard(pattern, &name[1..]),
        (Some('?'), Some(_)) => wildcard(&pattern[1..], &name[1..]),
        (Some(p), Some(n)) => p == n && wildcard(&pattern[1..], &name[1..]),
        // `*.*` also stands for names without a dot.
        (Some('.'), None) => pattern[1..] == ['*'],
        _ => false,
    }
}

/// What a search pattern finds.
pub fn matches<S: Space, H: Host<Space = S>>(c: C<S, H>, pattern: &str) -> Result<Vec<(String, Stat)>> {
    let (folder, last) = match pattern.rfind(['\\', '/']) {
        Some(i) => (&pattern[..i + 1], &pattern[i + 1..]),
        None => (".", pattern),
    };
    let folder = c.resolve(folder)?;
    if !last.contains(['*', '?']) {
        let path = c.resolve(pattern)?;
        let stat = c.w.stat(c.h, c.pid, &path)?;
        return Ok(vec![(files::name(&path).to_string(), stat)]);
    }
    if !c.w.stat(c.h, c.pid, &folder)?.folder {
        return fail(PATH_NOT_FOUND);
    }
    let mut list = c.h.list(&folder).unwrap_or_default();
    let own = Stat { folder: true, ..Stat::default() };
    list.splice(..0, [(".".to_string(), own), ("..".to_string(), own)]);
    let last: Vec<char> = last.to_lowercase().chars().collect();
    list.retain(|(n, _)| wildcard(&last, &n.to_lowercase().chars().collect::<Vec<_>>()));
    Ok(list)
}

fn next_file<S: Space, H: Host<Space = S>>(c: C<S, H>, object: &Object, at: u64, wide: bool) -> Result<u64> {
    let Object::Folder(folder) = object else { return fail(INVALID_HANDLE) };
    let mut folder = folder.lock();
    let Some((name, stat)) = folder.entries.get(folder.next).cloned() else { return fail(NO_MORE_FILES) };
    folder.next += 1;
    let mut out = description(stat);
    out.extend([0; 8]);
    let len = if wide { 592 } else { 320 };
    if wide {
        out.extend(name.encode_utf16().take(259).flat_map(u16::to_le_bytes));
    } else {
        out.extend(name.bytes().take(259));
    }
    out.resize(len, 0);
    c.mem()?.write(at, &out)?;
    Ok(1)
}

fn create_process<S: Space, H: Host<Space = S>>(c: C<S, H>, wide: bool) -> Result<u64> {
    let (application, line, env, folder, startup, out) = (c.a(0)?, c.a(1)?, c.a(6)?, c.a(7)?, c.a(8)?, c.a(9)?);
    let flags = c.int(5)?;
    let get = |c: C<S, H>, at: u64| -> Result<String> {
        Ok(if at == 0 { String::new() } else if wide { c.mem()?.wide_string(at)? } else { c.mem()?.string(at)? })
    };
    let (application, line, folder) = (get(c, application)?, get(c, line)?, get(c, folder)?);
    let args = split(&line);
    let program = if application.is_empty() { args.first().cloned().unwrap_or_default() } else { application };
    // Next to this program, in the current folder, then in the path.
    let own = files::parent(&c.p()?.exe).to_string();
    let mut found = None;
    for name in [program.clone(), format!("{program}.exe")] {
        let places = if name.contains(['\\', '/']) { vec![name] } else { vec![format!("{own}/{name}"), name.clone(), format!("/apps/{name}")] };
        for place in places {
            let path = c.resolve(&place)?;
            if found.is_none() && c.w.stat(c.h, c.pid, &path).is_ok_and(|s| !s.folder) {
                found = Some(path);
            }
        }
    }
    let path = found.ok_or(Stop::Error(FILE_NOT_FOUND, 0))?;
    let env = match env {
        0 => c.p()?.environment_list(),
        mut at => {
            let (mut list, unicode) = (Vec::new(), flags & 0x400 != 0);
            loop {
                let line = if unicode { c.mem()?.wide_string(at)? } else { c.mem()?.string(at)? };
                if line.is_empty() || list.len() > 1000 {
                    break list;
                }
                at += if unicode { 2 * line.encode_utf16().count() as u64 + 2 } else { line.len() as u64 + 1 };
                list.push(line);
            }
        }
    };
    let own_handles = c.mem()?.u32(startup + 60)? & 0x100 != 0;
    let mut fds = Vec::new();
    for i in 0..3 {
        let h = if own_handles { c.mem()?.u64(startup + 80 + 8 * i)? } else { handle(i as i32) };
        fds.push(c.object(h).unwrap_or(Object::Null));
    }
    let cwd = if folder.is_empty() { c.p()?.cwd.clone() } else { c.resolve(&folder)? };
    let args = if args.is_empty() { vec![path.clone()] } else { args };
    let pid = match c.w.spawn(c.h, c.pid, &path, args, env, cwd, fds) {
        Ok(pid) => pid,
        Err(why) => {
            let session = c.p()?.session;
            c.w.report(session, &format!("{path}：{why}"));
            return fail(193);
        }
    };
    let thread = Object::Thread(pid, c.w.tasks.get(&pid).and_then(|t| t.win.exit.clone()).unwrap_or_default());
    let handles = (c.install(Object::Process(pid))?, c.install(thread)?);
    let mem = c.mem()?;
    mem.put_u64(out, handles.0)?;
    mem.put_u64(out + 8, handles.1)?;
    mem.put_u32(out + 16, pid)?;
    mem.put_u32(out + 20, pid)?;
    Ok(1)
}

pub fn message(code: u32) -> Option<&'static str> {
    Some(match code {
        0 => "The operation completed successfully.",
        INVALID_FUNCTION => "Incorrect function.",
        FILE_NOT_FOUND => "The system cannot find the file specified.",
        PATH_NOT_FOUND => "The system cannot find the path specified.",
        ACCESS_DENIED => "Access is denied.",
        INVALID_HANDLE => "The handle is invalid.",
        NOT_ENOUGH_MEMORY => "Not enough memory resources are available to process this command.",
        NO_MORE_FILES => "There are no more files.",
        NOT_SUPPORTED => "The request is not supported.",
        80 => "The file exists.",
        INVALID_PARAMETER => "The parameter is incorrect.",
        BROKEN_PIPE => "The pipe has been ended.",
        112 => "There is not enough space on the disk.",
        INSUFFICIENT_BUFFER => "The data area passed to a system call is too small.",
        MOD_NOT_FOUND => "The specified module could not be found.",
        PROC_NOT_FOUND => "The specified procedure could not be found.",
        145 => "The directory is not empty.",
        ALREADY_EXISTS => "Cannot create a file when that file already exists.",
        193 => "This is not a valid Win32 application.",
        ENVVAR_NOT_FOUND => "The system could not find the environment option that was entered.",
        267 => "The directory name is invalid.",
        TIMEOUT => "This operation returned because the timeout period expired.",
        10047 => "An address incompatible with the requested protocol was used.",
        _ => return None,
    })
}

