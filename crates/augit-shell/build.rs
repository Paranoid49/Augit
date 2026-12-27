//! 生成并嵌入 Windows 版本资源与 Augit 图标。

use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=resources/augit.ico");
    println!("cargo:rerun-if-env-changed=AUGIT_BUILD_VERSION");

    let version = env::var("AUGIT_BUILD_VERSION")
        .unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_owned())
        .split('+')
        .next()
        .unwrap_or("0.0.0")
        .to_owned();
    let core = version.split('-').next().unwrap_or("0.0.0");
    let numbers: Vec<u16> = core
        .split('.')
        .map(|part| part.parse::<u16>().unwrap_or(0))
        .collect();
    let major = numbers.first().copied().unwrap_or(0);
    let minor = numbers.get(1).copied().unwrap_or(0);
    let patch = numbers.get(2).copied().unwrap_or(0);

    let icon = fs::canonicalize("resources/augit.ico").expect("Augit 图标缺失");
    let icon_path = icon.to_string_lossy().replace('\\', "\\\\");
    let resource = format!(
        "1 ICON \"{icon_path}\"\n\
         1 VERSIONINFO\n\
         FILEVERSION {major},{minor},{patch},0\n\
         PRODUCTVERSION {major},{minor},{patch},0\n\
         FILEFLAGSMASK 0x3fL\n\
         FILEFLAGS 0x0L\n\
         FILEOS 0x40004L\n\
         FILETYPE 0x1L\n\
         FILESUBTYPE 0x0L\n\
         BEGIN\n\
         BLOCK \"StringFileInfo\"\n\
         BEGIN\n\
         BLOCK \"040904b0\"\n\
         BEGIN\n\
         VALUE \"CompanyName\", \"Augit contributors\"\n\
         VALUE \"FileDescription\", \"Augit\"\n\
         VALUE \"FileVersion\", \"{version}\"\n\
         VALUE \"InternalName\", \"Augit\"\n\
         VALUE \"OriginalFilename\", \"Augit.exe\"\n\
         VALUE \"ProductName\", \"Augit\"\n\
         VALUE \"ProductVersion\", \"{version}\"\n\
         END\n\
         END\n\
         BLOCK \"VarFileInfo\"\n\
         BEGIN\n\
         VALUE \"Translation\", 0x409, 1200\n\
         END\n\
         END\n"
    );
    let generated = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR")).join("augit.rc");
    fs::write(&generated, resource).expect("写入生成的资源脚本");
    embed_resource::compile(&generated, embed_resource::NONE)
        .manifest_optional()
        .expect("编译 Windows 资源");
}
