//! Launch-readiness preflight. The inspector never substitutes a DLL or a test
//! program for the game. All checks inspect file metadata without executing it.

use crate::config::{AppxManifest, GameConfig};
use crate::inventory::InvFile;
use crate::pe::PeInfo;
use crate::{Cancel, Error, Result};
use serde::Serialize;
use std::fs::{self, File};
use std::path::Path;

#[derive(Debug, Clone, Serialize)]
pub struct RuntimePreflight {
    pub declared_executable: Option<String>,
    pub executable_found: bool,
    pub executable_path: Option<String>,
    pub title_id: String,
    pub store_id: String,
    pub package_version: String,
    pub target_device_family: String,
    pub pe_static: Option<PeInfo>,
    pub missing_dependencies: Vec<String>,
    pub launch_ready: bool,
    pub blockers: Vec<String>,
    pub compatibility_layer_status: String,
}

pub fn read_configuration(root: &Path) -> (Option<GameConfig>, Option<AppxManifest>) {
    let read = |name| {
        crate::safe_path::resolve_within(root, name)
            .and_then(|p| crate::safe_path::read_text(&p, 1 << 20))
            .ok()
    };
    (
        read("MicrosoftGame.Config").and_then(|text| crate::config::parse_game_config(&text).ok()),
        read("appxmanifest.xml").and_then(|text| crate::config::parse_appxmanifest(&text).ok()),
    )
}

pub fn parse_verified_candidate(path: &Path, expected: &str, cancel: &Cancel) -> Result<PeInfo> {
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Format(
            "expected SHA-256 must have 64 hex digits".into(),
        ));
    }
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || crate::safe_path::is_link(&metadata) {
        return Err(Error::Format("candidate must be a regular file".into()));
    }
    let mut file = File::open(path)?;
    let snapshot = file.metadata()?;
    let digest = crate::hash::sha256_open_file(&mut file, snapshot.len(), cancel, &mut |_| {})?;
    if !digest.eq_ignore_ascii_case(expected) {
        return Err(Error::Format(format!(
            "candidate SHA-256 mismatch: {digest}"
        )));
    }
    let pe = crate::pe::parse_open_file(&mut file)?;
    let after = file.metadata()?;
    if after.len() != snapshot.len() || after.modified().ok() != snapshot.modified().ok() {
        return Err(Error::InputChanged);
    }
    Ok(pe)
}

pub fn run(
    root: &Path,
    files: &[InvFile],
    cfg: Option<&GameConfig>,
    manifest: Option<&AppxManifest>,
    candidate: Option<(&Path, PeInfo)>,
) -> RuntimePreflight {
    let declared = cfg
        .and_then(|c| c.executables.first())
        .map(|e| e.name.clone())
        .or_else(|| manifest.map(|m| m.executable.clone()))
        .filter(|s| !s.is_empty());
    let family = cfg
        .and_then(|c| c.executables.first())
        .map(|e| e.target_device_family.clone())
        .unwrap_or_default();

    let mut pf = RuntimePreflight {
        declared_executable: declared.clone(),
        executable_found: false,
        executable_path: None,
        title_id: cfg.map(|c| c.title_id.clone()).unwrap_or_default(),
        store_id: cfg.map(|c| c.store_id.clone()).unwrap_or_default(),
        package_version: cfg
            .map(|c| c.identity_version.clone())
            .filter(|s| !s.is_empty())
            .or_else(|| manifest.map(|m| m.identity_version.clone()))
            .unwrap_or_default(),
        target_device_family: family,
        pe_static: None,
        missing_dependencies: Vec::new(),
        launch_ready: false,
        blockers: Vec::new(),
        compatibility_layer_status:
            "not_tested: XCL/ScarlettX are external layers; a full permitted package is required"
                .into(),
    };

    let Some(name) = declared else {
        pf.blockers
            .push("Конфигурация не объявляет исполняемый файл".into());
        return pf;
    };

    let (location, pe) = match candidate {
        Some((path, pe)) => (path.display().to_string(), Ok(pe)),
        None => {
            let Some(entry) = files.iter().find(|f| f.rel.eq_ignore_ascii_case(&name)) else {
                pf.blockers.push(format!(
                    "В манифесте указан исполняемый файл, отсутствующий в папке: {name}"
                ));
                return pf;
            };
            let pe = crate::safe_path::resolve_within(root, &entry.rel)
                .and_then(|path| crate::pe::parse(&path));
            (entry.rel.clone(), pe)
        }
    };
    pf.executable_found = true;
    pf.executable_path = Some(location);

    match pe {
        Ok(pe) => {
            if pe.machine != 0x8664 {
                pf.blockers.push(format!(
                    "Неподдерживаемая машина PE для Scarlett: 0x{:04x} (ожидается x64)",
                    pe.machine
                ));
            }
            if pe.is_dll || !pe.entry_in_executable_section {
                pf.blockers
                    .push("PE без исполняемой точки входа — не игровой модуль".into());
            }
            let known: Vec<String> = files
                .iter()
                .filter(|f| matches!(f.kind, crate::formats::FileKind::PeDll))
                .map(|f| f.rel.rsplit('/').next().unwrap_or(&f.rel).to_lowercase())
                .collect();
            for imp in &pe.imports {
                let base = imp.rsplit(['/', '\\']).next().unwrap_or(imp).to_lowercase();
                if !known.contains(&base) && !is_system_dll(&base) {
                    pf.missing_dependencies.push(imp.clone());
                }
            }
            if !pf.missing_dependencies.is_empty() {
                pf.blockers.push(format!(
                    "Отсутствуют зависимости: {}",
                    pf.missing_dependencies.join(", ")
                ));
            }
            pf.pe_static = Some(pe);
        }
        Err(e) => {
            pf.blockers
                .push(format!("Статический разбор PE не удался: {e}"));
        }
    }

    // Even with a complete static picture, launching requires an explicit
    // permitted full package and a documented compatibility layer session.
    pf.blockers
        .push("Статическая проверка. Тестовый запуск не выполнялся.".into());
    pf.launch_ready = false;
    pf
}

fn is_system_dll(name: &str) -> bool {
    const SYS: &[&str] = &[
        "kernel32.dll",
        "user32.dll",
        "gdi32.dll",
        "advapi32.dll",
        "shell32.dll",
        "ole32.dll",
        "oleaut32.dll",
        "ws2_32.dll",
        "winmm.dll",
        "version.dll",
        "bcrypt.dll",
        "ncrypt.dll",
        "crypt32.dll",
        "wintrust.dll",
        "dbghelp.dll",
        "dxgi.dll",
        "d3d11.dll",
        "d3d12.dll",
        "xinput1_4.dll",
        "xaudio2_9.dll",
        "winhttp.dll",
        "iphlpapi.dll",
        "secur32.dll",
        "userenv.dll",
        "profapi.dll",
        "setupapi.dll",
        "cfgmgr32.dll",
        "powrprof.dll",
        "propsys.dll",
        "shlwapi.dll",
        "msvcrt.dll",
        "ntdll.dll",
        "api-ms-win-",
        "ext-ms-win-",
        "d3dcompiler_47.dll",
        "dxcore.dll",
        "wininet.dll",
        "normaliz.dll",
        "wldap32.dll",
        "cryptbase.dll",
        "msasn1.dll",
        "gpapi.dll",
        "dwmapi.dll",
        "uxtheme.dll",
        "imm32.dll",
        "msctf.dll",
        "combase.dll",
        "rpcrt4.dll",
        "sspicli.dll",
        "cryptsp.dll",
        "windows.storage.dll",
        "kernel.appcore.dll",
        "devobj.dll",
        "drprov.dll",
        "ntmarta.dll",
        "winsta.dll",
        "xmlreader.dll",
    ];
    SYS.contains(&name) || name.starts_with("api-ms-win-") || name.starts_with("ext-ms-win-")
}
