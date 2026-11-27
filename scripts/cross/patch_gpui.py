#!/usr/bin/env python3
"""Makes a cross-build copy of GPUI 0.2.2 whose Windows shaders compile at run time.

Usage: patch_gpui.py <registry gpui-0.2.2 dir> <output dir>

Only for Windows test builds made on Linux (decision 039). GPUI compiles its Direct3D
shaders with Microsoft's fxc.exe, which only runs on Windows, so a Linux-made build
cannot contain precompiled shaders. This copy instead embeds the HLSL source and compiles
it when the app starts, with the d3dcompiler_47.dll that ships with Windows 10 and 11
(GPUI's own debug builds already compile at run time; this makes release builds do the
same, from embedded source instead of a path on the build machine).

Every edit must match exactly once, so a different GPUI version fails loudly here instead
of producing a broken exe. Official builds (CI, Windows PCs) never use this copy.
"""

import shutil
import sys
from pathlib import Path

def replace_once(text: str, old: str, new: str, what: str) -> str:
    count = text.count(old)
    if count != 1:
        sys.exit(f"patch_gpui: expected exactly one match for {what}, found {count}")
    return text.replace(old, new, 1)

def patch_build_rs(path: Path) -> None:
    text = path.read_text()
    text = replace_once(
        text,
        '    println!("cargo::rustc-check-cfg=cfg(gles)");\n',
        '    println!("cargo::rustc-check-cfg=cfg(gles)");\n'
        "\n"
        "    // shellf cross-build patch (shellf decision 039): fxc.exe only runs on Windows, so a\n"
        "    // Windows build made elsewhere embeds the HLSL source and compiles it at run time.\n"
        '    println!("cargo::rustc-check-cfg=cfg(gpui_runtime_shaders)");\n'
        '    if target.as_deref() == Ok("windows") && !cfg!(target_os = "windows") {\n'
        '        println!("cargo:rustc-cfg=gpui_runtime_shaders");\n'
        "        shellf_cross::write_combined_shaders();\n"
        "    }\n",
        "build.rs check-cfg line",
    )
    text += (
        "\n"
        "/// shellf cross-build patch: writes the Windows shaders with their one `#include`\n"
        "/// inlined, so they can be compiled from memory at run time.\n"
        "mod shellf_cross {\n"
        "    use std::path::PathBuf;\n"
        "\n"
        "    pub(super) fn write_combined_shaders() {\n"
        '        let dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap())\n'
        '            .join("src/platform/windows");\n'
        '        let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());\n'
        '        let alpha = std::fs::read_to_string(dir.join("alpha_correction.hlsl")).unwrap();\n'
        "        for (name, combined) in [\n"
        '            ("shaders.hlsl", "shaders_combined.hlsl"),\n'
        '            ("color_text_raster.hlsl", "color_text_raster_combined.hlsl"),\n'
        "        ] {\n"
        "            let path = dir.join(name);\n"
        '            println!("cargo:rerun-if-changed={}", path.display());\n'
        "            let source = std::fs::read_to_string(&path).unwrap();\n"
        '            let include = "#include \\"alpha_correction.hlsl\\"";\n'
        '            assert!(source.contains(include), "{name} no longer includes alpha_correction.hlsl");\n'
        "            std::fs::write(out.join(combined), source.replacen(include, &alpha, 1)).unwrap();\n"
        "        }\n"
        "    }\n"
        "}\n"
    )
    path.write_text(text)

NEW_BUILD_SHADER_BLOB = """    /// shellf cross-build patch: compiles the embedded shader source at run time with the
    /// d3dcompiler_47.dll that ships with Windows (same compiler and optimisation level as
    /// fxc.exe /O3 in the official build).
    #[cfg(gpui_runtime_shaders)]
    pub(super) fn build_shader_blob(entry: ShaderModule, target: ShaderTarget) -> Result<ID3DBlob> {
        let source: &str = if matches!(entry, ShaderModule::EmojiRasterization) {
            include_str!(concat!(env!("OUT_DIR"), "/color_text_raster_combined.hlsl"))
        } else {
            include_str!(concat!(env!("OUT_DIR"), "/shaders_combined.hlsl"))
        };
        let entry = format!(
            "{}_{}\\0",
            entry.as_str(),
            match target {
                ShaderTarget::Vertex => "vertex",
                ShaderTarget::Fragment => "fragment",
            }
        );
        let target = match target {
            ShaderTarget::Vertex => "vs_4_1\\0",
            ShaderTarget::Fragment => "ps_4_1\\0",
        };
        let mut compile_blob = None;
        let mut error_blob = None;
        unsafe {
            let ret = D3DCompile(
                source.as_ptr().cast(),
                source.len(),
                PCSTR::null(),
                None,
                None::<&windows::Win32::Graphics::Direct3D::ID3DInclude>,
                PCSTR::from_raw(entry.as_ptr()),
                PCSTR::from_raw(target.as_ptr()),
                D3DCOMPILE_OPTIMIZATION_LEVEL3,
                0,
                &mut compile_blob,
                Some(&mut error_blob),
            );
            if ret.is_err() {
                let Some(error_blob) = error_blob else {
                    return Err(anyhow::anyhow!("{ret:?}"));
                };
                let error_string =
                    std::ffi::CStr::from_ptr(error_blob.GetBufferPointer() as *const i8)
                        .to_string_lossy();
                log::error!("Shader compile error: {}", error_string);
                return Err(anyhow::anyhow!("Compile error: {}", error_string));
            }
        }
        compile_blob.ok_or_else(|| anyhow::anyhow!("D3DCompile returned no shader"))
    }

"""

def patch_renderer(path: Path) -> None:
    text = path.read_text()
    runtime = "#[cfg(any(debug_assertions, gpui_runtime_shaders))]"
    precompiled = "#[cfg(not(any(debug_assertions, gpui_runtime_shaders)))]"
    from_file = "#[cfg(all(debug_assertions, not(gpui_runtime_shaders)))]"

    text = replace_once(
        text,
        "    #[cfg(debug_assertions)]\n    use windows::{\n        Win32::Graphics::Direct3D::{\n"
        "            Fxc::{D3DCOMPILE_DEBUG, D3DCOMPILE_SKIP_OPTIMIZATION, D3DCompileFromFile},\n",
        f"    #[cfg(gpui_runtime_shaders)]\n"
        "    use windows::{\n"
        "        Win32::Graphics::Direct3D::{\n"
        "            Fxc::{D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile},\n"
        "            ID3DBlob,\n"
        "        },\n"
        "        core::PCSTR,\n"
        "    };\n"
        "\n"
        f"    {from_file}\n    use windows::{{\n        Win32::Graphics::Direct3D::{{\n"
        "            Fxc::{D3DCOMPILE_DEBUG, D3DCOMPILE_SKIP_OPTIMIZATION, D3DCompileFromFile},\n",
        "shader imports",
    )
    text = replace_once(
        text,
        "        inner: &'t [u8],\n\n        #[cfg(debug_assertions)]\n        _blob: ID3DBlob,\n",
        f"        inner: &'t [u8],\n\n        {runtime}\n        _blob: ID3DBlob,\n",
        "RawShaderBytes field",
    )
    text = replace_once(
        text,
        "            #[cfg(not(debug_assertions))]\n            {\n"
        "                Ok(Self::from_bytes(module, target))\n            }\n"
        "            #[cfg(debug_assertions)]\n            {\n"
        "                let blob = build_shader_blob(module, target)?;\n",
        f"            {precompiled}\n            {{\n"
        "                Ok(Self::from_bytes(module, target))\n            }\n"
        f"            {runtime}\n            {{\n"
        "                let blob = build_shader_blob(module, target)?;\n",
        "RawShaderBytes::new",
    )
    text = replace_once(
        text,
        "        #[cfg(not(debug_assertions))]\n        fn from_bytes(",
        f"        {precompiled}\n        fn from_bytes(",
        "from_bytes",
    )
    text = replace_once(
        text,
        "    #[cfg(debug_assertions)]\n    pub(super) fn build_shader_blob(",
        NEW_BUILD_SHADER_BLOB + f"    {from_file}\n    pub(super) fn build_shader_blob(",
        "build_shader_blob",
    )
    text = replace_once(
        text,
        '    #[cfg(not(debug_assertions))]\n    include!(concat!(env!("OUT_DIR"), "/shaders_bytes.rs"));\n',
        f'    {precompiled}\n    include!(concat!(env!("OUT_DIR"), "/shaders_bytes.rs"));\n',
        "shaders_bytes include",
    )
    text = replace_once(
        text,
        "    #[cfg(debug_assertions)]\n    impl ShaderModule {\n        pub fn as_str(",
        f"    {runtime}\n    impl ShaderModule {{\n        pub fn as_str(",
        "ShaderModule::as_str",
    )
    path.write_text(text)

def main() -> None:
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    src, dst = Path(sys.argv[1]), Path(sys.argv[2])
    if not (src / "Cargo.toml").is_file() or 'version = "0.2.2"' not in (src / "Cargo.toml").read_text():
        sys.exit(f"patch_gpui: {src} is not the gpui 0.2.2 crate")
    if dst.exists():
        shutil.rmtree(dst)
    shutil.copytree(src, dst)
    patch_build_rs(dst / "build.rs")
    patch_renderer(dst / "src/platform/windows/directx_renderer.rs")
    print(f"patch_gpui: wrote {dst}")

if __name__ == "__main__":
    main()
