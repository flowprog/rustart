//! fxc.exe 替身：调用系统自带的 D3DCompiler_47.dll 的 `D3DCompile` API 编译 HLSL，
//! 输出与 `fxc /Fh /Vn` 兼容的 C 头文件（gpui 的 build.rs 只解析
//! `const BYTE <名字>[] = { 0x.., ... };` 形式）。
//!
//! 用途：在没有安装 Windows SDK（缺少 fxc.exe）的机器上执行 `cargo build --release`。
//! gpui 在 release（非 debug_assertions）下会用 fxc 预编译 DirectX 着色器，
//! 通过 `GPUI_FXC_PATH` 环境变量指向本程序即可。
//!
//! 用法（由 gpui build.rs 调用）：
//! ```text
//! fxc_shim /T <profile> /E <entry> /Fh <output.h> /Vn <NAME> [/O3] <src.hlsl>
//! ```

use std::ffi::c_void;
use windows::core::PCSTR;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

/// D3DCOMPILE_OPTIMIZATION_LEVEL3（对应 fxc /O3）
const D3DCOMPILE_OPTIMIZATION_LEVEL3: u32 = 0x8000;
const S_OK: i32 = 0;

/// ID3DBlob 的 COM vtable（手动布局，避免引入完整 COM 绑定）。
#[repr(C)]
struct ID3DBlob {
    vtbl: *const ID3DBlobVtbl,
}

#[repr(C)]
struct ID3DBlobVtbl {
    query_interface: usize,
    add_ref: usize,
    release: usize,
    get_buffer_pointer: unsafe extern "system" fn(*mut ID3DBlob) -> *mut c_void,
    get_buffer_size: unsafe extern "system" fn(*mut ID3DBlob) -> usize,
}

impl ID3DBlob {
    unsafe fn bytes(&self) -> &[u8] {
        unsafe {
            let this = self as *const _ as *mut ID3DBlob;
            std::slice::from_raw_parts(
                ((*self.vtbl).get_buffer_pointer)(this) as *const u8,
                ((*self.vtbl).get_buffer_size)(this),
            )
        }
    }

    unsafe fn release(&self) {
        unsafe {
            let this = self as *const _ as *mut ID3DBlob;
            let release: unsafe extern "system" fn(*mut ID3DBlob) -> usize =
                std::mem::transmute((*self.vtbl).release);
            release(this);
        }
    }
}

type D3DCompileFn = unsafe extern "system" fn(
    src: *const c_void,
    src_len: usize,
    source_name: PCSTR,
    defines: *const c_void,
    include: *const c_void,
    entry_point: PCSTR,
    target: PCSTR,
    flags1: u32,
    flags2: u32,
    code: *mut *mut ID3DBlob,
    error_msgs: *mut *mut ID3DBlob,
) -> i32;

fn main() {
    let mut profile: Option<String> = None;
    let mut entry: Option<String> = None;
    let mut out_header: Option<String> = None;
    let mut var_name: Option<String> = None;
    let mut source: Option<String> = None;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        match a.as_str() {
            "/T" | "/E" | "/Fh" | "/Vn" => {
                let val = args.get(i + 1).cloned().unwrap_or_default();
                match a.as_str() {
                    "/T" => profile = Some(val),
                    "/E" => entry = Some(val),
                    "/Fh" => out_header = Some(val),
                    _ => var_name = Some(val),
                }
                i += 2;
            }
            other if other.starts_with('/') => {
                i += 1; // /O3 等开关：优化等级固定用 LEVEL3，忽略
            }
            _ => {
                source = Some(a.clone());
                i += 1;
            }
        }
    }

    let (Some(profile), Some(entry), Some(out_header), Some(var_name), Some(source)) =
        (profile, entry, out_header, var_name, source)
    else {
        eprintln!("fxc_shim: 参数不完整（/T /E /Fh /Vn <src>）");
        std::process::exit(2);
    };

    let hlsl = match std::fs::read_to_string(&source) {
        Ok(text) => text,
        Err(e) => {
            eprintln!("fxc_shim: 读取着色器源码失败 {source}: {e}");
            std::process::exit(2);
        }
    };
    // 内联本地 #include "..."（D3DCompile 无 include 处理器；gpui 只用本地包含）
    let hlsl = inline_includes(&hlsl, std::path::Path::new(&source), 0);
    let hlsl = hlsl.into_bytes();

    let compiled = match compile(&hlsl, &entry, &profile) {
        Ok(bytes) => bytes,
        Err(msg) => {
            eprintln!("fxc_shim: 着色器编译失败（{entry}, {profile}）：\n{msg}");
            std::process::exit(1);
        }
    };

    // 输出与 fxc /Fh /Vn 兼容的头文件（gpui build.rs 只解析 const BYTE ... = {...};）
    let mut body = String::from("const BYTE ");
    body.push_str(&var_name);
    body.push_str("[] =\n{\n");
    for chunk in compiled.chunks(16) {
        body.push_str("  ");
        for b in chunk {
            body.push_str(&format!("0x{b:02x},"));
        }
        body.push('\n');
    }
    body.push_str("};\n");

    if let Err(e) = std::fs::write(&out_header, body) {
        eprintln!("fxc_shim: 写出头文件失败 {out_header}: {e}");
        std::process::exit(2);
    }
}

/// 递归内联 `#include "本地文件"`（相对于包含文件所在目录，深度上限防环）。
fn inline_includes(source: &str, source_path: &std::path::Path, depth: usize) -> String {
    const MAX_DEPTH: usize = 8;
    if depth > MAX_DEPTH {
        return source.to_string();
    }
    let dir = source_path.parent().unwrap_or(std::path::Path::new("."));
    let mut out = String::with_capacity(source.len());
    for line in source.lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("#include") {
            let rest = rest.trim_start();
            if let Some(name) = rest
                .strip_prefix('"')
                .and_then(|r| r.strip_suffix('"'))
            {
                let include_path = dir.join(name);
                if let Ok(content) = std::fs::read_to_string(&include_path) {
                    out.push_str(&inline_includes(&content, &include_path, depth + 1));
                    out.push('\n');
                    continue;
                }
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn compile(hlsl: &[u8], entry: &str, profile: &str) -> Result<Vec<u8>, String> {    unsafe {
        let dll = LoadLibraryW(windows::core::w!("D3DCompiler_47.dll"))
            .map_err(|e| format!("加载 D3DCompiler_47.dll 失败（缺系统组件）: {e}"))?;
        let proc = GetProcAddress(dll, windows::core::s!("D3DCompile"))
            .ok_or_else(|| "找不到 D3DCompile 导出函数".to_string())?;
        let d3d_compile: D3DCompileFn = std::mem::transmute(proc);

        let entry_c = format!("{entry}\0");
        let profile_c = format!("{profile}\0");
        let name_c = format!("shader\0");

        let mut code: *mut ID3DBlob = std::ptr::null_mut();
        let mut errors: *mut ID3DBlob = std::ptr::null_mut();
        let hr = d3d_compile(
            hlsl.as_ptr() as *const c_void,
            hlsl.len(),
            PCSTR(name_c.as_ptr()),
            std::ptr::null(),
            std::ptr::null(),
            PCSTR(entry_c.as_ptr()),
            PCSTR(profile_c.as_ptr()),
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            &mut errors,
        );
        if hr != S_OK {
            let msg = if !errors.is_null() {
                let text = (*errors).bytes().to_vec();
                (*errors).release();
                String::from_utf8_lossy(&text).into_owned()
            } else {
                format!("HRESULT 0x{hr:08x}")
            };
            return Err(msg);
        }
        let bytes = (*code).bytes().to_vec();
        (*code).release();
        Ok(bytes)
    }
}
