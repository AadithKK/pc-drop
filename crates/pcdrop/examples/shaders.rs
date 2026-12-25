//! Compiles the shaders into what the app includes. Run it after changing
//! one: `cargo run -p pcdrop --example shaders`. It doesn't include the
//! app's own graphics code, which needs its results.

use std::path::Path;

use windows::Win32::Graphics::Direct3D::Fxc::{
    D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCOMPILE_WARNINGS_ARE_ERRORS, D3DCompile,
};
use windows::core::PCSTR;

fn main() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("shaders");
    for (name, target) in [("screen", "vs_4_0"), ("glass", "ps_4_0")] {
        let source = std::fs::read(dir.join(format!("{name}.hlsl"))).unwrap();
        let target = format!("{target}\0");
        let (mut code, mut errors) = (None, None);
        // SAFETY: the source with its length, and zero-terminated names.
        let bytes = unsafe {
            let result = D3DCompile(
                source.as_ptr().cast(),
                source.len(),
                PCSTR::null(),
                None,
                None,
                PCSTR(c"main".as_ptr().cast()),
                PCSTR(target.as_ptr()),
                D3DCOMPILE_OPTIMIZATION_LEVEL3 | D3DCOMPILE_WARNINGS_ARE_ERRORS,
                0,
                &mut code,
                Some(&mut errors),
            );
            let slice = |b: &windows::Win32::Graphics::Direct3D::ID3DBlob| {
                std::slice::from_raw_parts(b.GetBufferPointer().cast::<u8>(), b.GetBufferSize())
                    .to_vec()
            };
            if result.is_err() {
                let why = errors.as_ref().map(slice).unwrap_or_default();
                eprintln!("{name}: {}", String::from_utf8_lossy(&why));
                std::process::exit(1);
            }
            slice(code.as_ref().unwrap())
        };
        std::fs::write(dir.join(format!("{name}.cso")), &bytes).unwrap();
        println!("{name}: {} bytes", bytes.len());
    }
}
