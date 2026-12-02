// The launch and crash reports are single `serde_json::json!` literals.
#![recursion_limit = "256"]
mod classify;
mod cli;
mod crt_audit;
mod dbg;
mod diagnostics;
mod drive;
mod engine;
mod frames;
mod gui;
mod i18n;
mod launch;
mod launch_profile;
mod pipeline;
mod report_mcp;
mod selfcheck;
mod selftest;
mod settings;
mod shaders;
mod window_title;
mod xcl;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(|s| s.as_str()) {
        // Double click in the game folder: the engine path (embedded runtime, shaders
        // precompiled once, frame generation off).
        None => match engine::package_folder() {
            Some(root) => engine::play(&root, &engine::PlayOptions::default()),
            None => gui::run(None),
        },
        Some("play") => engine::play_command(&args[1..]),
        Some("bench") => engine::bench_command(&args[1..]),
        Some("gui") => gui::run(args.get(1).cloned()),
        Some("launch") => launch::run(&args[1..]),
        Some("scan") => cli::scan(&args[1..]),
        Some("exe-check") => cli::exe_check(&args[1..]),
        Some("boot-xcl") => xcl::boot(&args[1..]),
        Some("runtime-proof") if args.len() == 2 => {
            let path = std::path::Path::new(&args[1]);
            match uee_d3d12::proof::prove(path) {
                Ok(report) => {
                    println!("{}", report.display());
                    0
                }
                Err(error) => {
                    eprintln!("runtime-proof: {error}");
                    1
                }
            }
        }
        Some("components") if args.len() == 3 => match components(&args[1], &args[2]) {
            Ok(true) => 0,
            Ok(false) => 1,
            Err(error) => {
                eprintln!("components: {error}");
                1
            }
        },
        Some("upscale-plan") => match upscale_plan(&args[1..]) {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("upscale-plan: {error}");
                1
            }
        },
        Some("selftest") => cli::selftest(),
        Some("categories") if args.len() == 1 => {
            println!("{:#}", diagnostics::vocabulary());
            0
        }
        Some("mcp-reports") if args.len() == 2 => {
            match report_mcp::run(std::path::Path::new(&args[1])) {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("MCP: {e}");
                    1
                }
            }
        }
        // Options without a command, run inside a package folder, belong to launch.
        Some(other)
            if other.starts_with('-')
                && std::env::current_dir()
                    .ok()
                    .and_then(|d| launch::detect(&d))
                    .is_some() =>
        {
            launch::run(&args)
        }
        // Static: no process is started.
        Some("embedded-info") if args.len() == 1 => launch::embedded_info(),
        Some("abi-selftest") if args.len() == 1 => selfcheck::abi_selftest(),
        Some("staging-selftest") if args.len() == 1 => selfcheck::staging_selftest(),
        Some("static-audit") => selfcheck::static_audit(&args[1..]),
        Some("crt-audit") => launch::crt_audit_command(&args[1..]),
        Some("compile-shaders") => shaders::compile_command(&args[1..]),
        Some("help") | Some("--help") | Some("-h") => {
            print_usage();
            0
        }
        Some(other) => {
            eprintln!("Неизвестная команда: {other}\n");
            print_usage();
            2
        }
    };
    std::process::exit(code);
}

/// Resolve every component declared in the manifest against the system directory.
/// Nothing is loaded here: this is the check a first run performs before it may load.
fn components(manifest_path: &str, dir: &str) -> Result<bool, String> {
    use xbs_upstream::{check_search_dir, resolve, Manifest};
    let text =
        std::fs::read_to_string(manifest_path).map_err(|e| format!("{manifest_path}: {e}"))?;
    let manifest = Manifest::parse(&text).map_err(|e| e.detail().to_string())?;
    let dir = check_search_dir(std::path::Path::new(dir)).map_err(|e| e.detail().to_string())?;
    let mut all_verified = true;
    for name in manifest.names() {
        match resolve(&manifest, name, &dir) {
            xbs_upstream::Resolution::Verified {
                path,
                sha256,
                bytes,
                ..
            } => {
                println!(
                    "{name}: OK {} bytes={bytes} sha256={sha256}",
                    path.display()
                );
            }
            xbs_upstream::Resolution::Refused { reason, .. } => {
                println!("{name}: REFUSED {reason}");
                all_verified = false;
            }
        }
    }
    Ok(all_verified)
}

/// The upscaler plan for an output size: every mode's render size and the
/// library's mode numbers, the mode taken, and the frame-generation rectangle
/// of an optional spec (`auto`, `off`, `<top>,<bottom>`).
fn upscale_plan(args: &[String]) -> Result<(), String> {
    use xbs_upscale::{band, mode};
    let Some(output) = args.first() else {
        return Err("usage: upscale-plan <WIDTHxHEIGHT> [mode] [fg-rect]".into());
    };
    let (w, h) = output
        .split_once(['x', 'X'])
        .ok_or_else(|| format!("'{output}': expected WIDTHxHEIGHT"))?;
    let size = [
        w.trim()
            .parse::<u32>()
            .map_err(|_| format!("'{w}': not a width"))?,
        h.trim()
            .parse::<u32>()
            .map_err(|_| format!("'{h}': not a height"))?,
    ];
    if size[0] == 0 || size[1] == 0 {
        return Err("a size of zero has no plan".into());
    }
    let asked = match args.get(1) {
        Some(name) => mode::Mode::from_name(name).ok_or_else(|| {
            format!(
                "'{name}': unknown mode (dlaa, quality, balanced, performance, ultraperformance)"
            )
        })?,
        None => mode::Mode::Quality,
    };
    println!("upscale plan for {}x{}", size[0], size[1]);
    println!(
        "{:<18}{:>7}{:>12}{:>4}{:>5}",
        "mode", "scale", "render", "sl", "ffx"
    );
    for mode in [
        mode::Mode::Dlaa,
        mode::Mode::Quality,
        mode::Mode::Balanced,
        mode::Mode::Performance,
        mode::Mode::UltraPerformance,
    ] {
        let render = mode.render_size(size);
        println!(
            "{:<18}{:>7.3}{:>12}{:>4}{:>5}",
            mode.name(),
            mode.scale(),
            format!("{}x{}", render[0], render[1]),
            mode.sl_mode(),
            mode.ffx_mode()
        );
    }
    let selected = asked.for_scene(true);
    let render = selected.render_size(size);
    println!(
        "selected: {} ({}x{}) preset={} ffx={}",
        selected.name(),
        render[0],
        render[1],
        mode::preset_name(mode::resolve(mode::AUTO, selected.sl_mode())),
        selected.ffx_mode()
    );
    if let Some(spec) = args.get(2) {
        let parsed = band::parse(spec).map_err(|error| format!("fg-rect: {error}"))?;
        let active = match parsed {
            band::Mode::Off => None,
            // Auto starts on the whole buffer and follows what detection sees.
            band::Mode::Auto => None,
            band::Mode::Manual(top, bottom) => band::manual_band(top, bottom, size[1]),
        };
        let requested = band::generation_rect(active, size[1], size[0]);
        // Frame generation is off in this build whatever was asked for: the
        // band is shown for reference, the plan's generation area is empty.
        let (policy, _) = crate::frames::FramePolicy::from_process_env();
        let rect = policy.generation_rect;
        println!(
            "fg-rect {spec}: requested {} (ignored: frame generation {})",
            match active {
                Some((top, bottom)) => format!("rows {top}..{bottom}"),
                None => "whole back buffer".into(),
            },
            policy.frame_generation.report_value()
        );
        println!(
            "requested area: left={} top={} right={} bottom={}",
            requested[0], requested[1], requested[2], requested[3]
        );
        println!(
            "generation_rect: [{}, {}, {}, {}]",
            rect[0], rect[1], rect[2], rect[3]
        );
    }
    Ok(())
}

fn print_usage() {
    println!(
        "XBOX-Inspector {} — инвентаризация Xbox-сборки, проверка открытых диапазонов, preflight запуска\n\n\
         Команды:\n\
         \x20 (без аргументов) | gui [папка]   запуск: пакет рядом → движок игры, иначе интерфейс\n\
         \x20 launch [папка] [--wait с] [--module name]  запуск с единым shim/profile pipeline\n\
         \x20 module: xmem | mandy | revictory | leila | victory-amd | unified\n\
         \x20 crt-audit [папка]                статический аудит CRT (без запуска)\n\
         \x20 embedded-info                    SHA-256 встроенных shim/DLL\n\
         \x20 scan <папка> [опции]             проверка в терминале\n\
         \x20 exe-check <папка> <EXE> <SHA-256>   статическая проверка внешнего EXE\n\
         \x20 boot-xcl <папка> <XCL> <SHA-256> <рабочая папка>   запуск через XCL\n\
         \x20 runtime-proof <новая рабочая папка>   проверка собственного D3D12-входа\n\
         \x20 components <манифест> <папка>     проверка SHA-256 внешних DLSS/FSR\n\
         \x20 upscale-plan <WxH> [режим] [fg]  план DLSS/FSR и прямоугольник FG\n\
         \x20 selftest                         self-тесты метода (8 ZLIB + учёт диапазонов)\n\n\
         \x20 mcp-reports <папка отчётов>     MCP stdio только для чтения отчётов\n\n\
         Опции scan:\n\
         \x20 --json <путь>      сохранить отчёт JSON\n\
         \x20 --md <путь>        сохранить отчёт Markdown\n\
         \x20 --work <папка>     каталог артефактов (по умолчанию рядом с exe: .\\work)\n\
         \x20 --indexes <папка>  каталог встроенных индексов (по умолчанию .\\indexes рядом с exe)\n\
         \x20 --index <файл>     дополнительный индекс диапазонов (можно несколько)\n\
         \x20 --hash-all         полный SHA-256 каждого файла (долго: сотни ГБ)\n\
         \x20 --deep             глубокая проверка блоков RDS5 (распаковка ZLIB, долго)\n\
         \x20 --scan-open        поиск открытых ZLIB/Bink потоков в RPF9\n\n\
         Исходная папка открывается только на чтение. Артефакты пишутся в --work.",
        env!("CARGO_PKG_VERSION")
    );
}
