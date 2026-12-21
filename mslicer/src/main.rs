#![windows_subsystem = "windows"]

use std::{
    env,
    fs::{self, File},
    panic,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

use anyhow::{Context, Result};
use eframe::NativeOptions;
use egui::{Vec2, ViewportBuilder};
use egui_wgpu::{WgpuConfiguration, WgpuSetup, WgpuSetupCreateNew};
use rfd::{MessageButtons, MessageDialog, MessageLevel};
use tracing::{info, level_filters::LevelFilter};
use tracing_subscriber::{filter, fmt::layer, layer::SubscriberExt, util::SubscriberInitExt};
use wgpu::{Adapter, Backends, DeviceDescriptor, DeviceType, DownlevelFlags, Features, Limits};

/// mslicer's version (crate version): shown as "based on mslicer" and written to project files.
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// ORSA's own release version (`ORSA_VERSION` at build time, else `mslicer/orsa-version.txt`;
/// see `build.rs`). Shown in the UI, embedded in the Windows exe and compared with the latest
/// ORSA release on GitHub by the (opt-in) update check.
const ORSA_VERSION: &str = env!("ORSA_VERSION");

#[macro_use]
mod i18n;
mod core;
mod interface;
mod render;
mod system;
mod task;
mod util;
use core::{App, config::Config};

use crate::system::{arguments::Args, icon};

/// ORSA: Oberfläche steht (App erzeugt) – davor zeigt ein Absturz einen Fehlerdialog.
static STARTED: AtomicBool = AtomicBool::new(false);

fn main() -> Result<()> {
    // Don't print panics on threads that are handled by the task system.
    let old_panic = panic::take_hook();
    panic::set_hook(Box::new(move |panic| {
        if thread::current().name() != Some("task_thread") {
            // ORSA: auch ins Protokoll (latest.log), sonst endet ein Absturz beim Start spurlos
            tracing::error!("Panic: {panic}");
            old_panic(panic);
            // ORSA: Absturz beim Start (z. B. Shader, den der Treiber ablehnt) – unter Windows ohne
            // Konsole sonst unsichtbar
            if !STARTED.load(Ordering::Relaxed) && thread::current().name() == Some("main") {
                let message = (panic.payload().downcast_ref::<String>().map(String::as_str))
                    .or_else(|| panic.payload().downcast_ref::<&str>().copied())
                    .unwrap_or("panic");
                startup_failed(message);
            }
        }
    }));

    let filter = filter::Targets::new()
        .with_default(LevelFilter::OFF)
        .with_target("experimental", LevelFilter::TRACE)
        .with_target("mslicer", LevelFilter::TRACE)
        .with_target("remote_print", LevelFilter::TRACE)
        .with_target("slicer", LevelFilter::TRACE)
        .with_target("tools", LevelFilter::TRACE);
    let format = tracing_subscriber::fmt::layer();
    let collector = egui_tracing::EventCollector::new();

    // ORSA: eigener Konfigurationsordner; beim ersten Start Inhalte aus mslicer übernehmen.
    let (config_dir, migrated) = system::config_dir().context("Locating config dir")?;
    fs::create_dir_all(&config_dir).context("Creating config dir")?;

    let log_file = File::create(config_dir.join("latest.log")).context("Opening log file")?;
    let file_layer = layer().with_writer(log_file).with_ansi(false);

    tracing_subscriber::registry()
        .with(filter)
        .with(format)
        .with(collector.clone())
        .with(file_layer)
        .init();
    info!("Starting ORSA v{ORSA_VERSION} (based on mslicer v{VERSION} by Connor Slade)");
    match &migrated {
        Some(Ok(legacy)) => info!(
            "Copied settings from {} to {} (first start of ORSA)",
            legacy.display(),
            config_dir.display()
        ),
        Some(Err(err)) => tracing::warn!("Copying settings from mslicer failed: {err:#}"),
        None => {}
    }
    let migrated = matches!(migrated, Some(Ok(_)));

    let args = Args::parse();
    #[allow(unused_mut)]
    let mut config = Config::load_or_default(&config_dir);
    // ORSA: Sprache vor allem anderen setzen – Chat-Zeilen vom Start („File opened: …“, „Settings
    // taken over …“) entstehen vor dem ersten Frame und würden sonst immer deutsch übersetzt
    crate::i18n::set_language(config.ui.language);
    let max_buffer_size = config.render.max_buffer_size;

    // ORSA: Dateien aus dem Finder (Apple Event) annehmen, auch die des Starts selbst
    system::open_files::install();

    #[cfg(windows)]
    crate::system::windows::check_install(&mut config, &args)?;
    #[cfg(not(windows))]
    if args.install {
        tracing::warn!("--install has no effect on non-windows platforms, ignoring.")
    }

    let wgpu_setup = WgpuSetupCreateNew {
        // ORSA: nur Vulkan, DX12 und Metal (WGPU_BACKEND hat Vorrang) – OpenGL kann weder Compute-
        // Shader noch `primitive_index`; mit ihm brach der Start in einer Windows-VM ab
        instance_descriptor: wgpu::InstanceDescriptor {
            backends: Backends::from_env().unwrap_or(Backends::PRIMARY),
            ..WgpuSetupCreateNew::default().instance_descriptor
        },
        native_adapter_selector: Some(Arc::new(move |adapters, surface| {
            select_adapter(adapters, surface, max_buffer_size)
        })),
        device_descriptor: Arc::new(move |adapter| device_descriptor(adapter, max_buffer_size)),
        ..Default::default()
    };

    let started = eframe::run_native(
        "ORSA",
        NativeOptions {
            viewport: ViewportBuilder::default()
                .with_inner_size(Vec2::new(1920.0, 1080.0))
                .with_drag_and_drop(true)
                .with_icon(icon()),
            depth_buffer: 24,
            stencil_buffer: 8,
            multisampling: 4,
            centered: true,
            wgpu_options: WgpuConfiguration {
                wgpu_setup: WgpuSetup::CreateNew(wgpu_setup),
                ..Default::default()
            },
            // Fixes crash on macOS (Observed on MacBook with touchbar running Sequoia)
            // See https://github.com/emilk/egui/discussions/7857
            persist_window: false,
            ..Default::default()
        },
        Box::new(|cc| {
            // ORSA: Dateien vom Start (Argumente bzw. Apple Event) – läuft schon eine Instanz,
            // bekommt sie die Dateien und diese beendet sich, bevor ihr Fenster erscheint.
            let mut open = args.open;
            system::open_files::take().into_iter().for_each(|path| open.insert(path));
            if system::open_files::forward(&open.paths(), system::live::port()) {
                info!("Files handed to the running ORSA, exiting");
                std::process::exit(0);
            }

            cc.egui_ctx.set_fonts(interface::glyphs::font_definitions());

            egui_extras::install_image_loaders(&cc.egui_ctx);

            let mut app = App::init(render::init_wgpu(cc), config_dir, config, collector);
            // Der eingebaute Chat braucht den Live-Kanal; mit Assistent aus nur über `--live`
            if args.live || app.config.ui.assistant {
                crate::system::live::connect(&mut app);
            }
            open.announced().start(&mut app);
            system::live_query::set_context(&cc.egui_ctx);
            if migrated {
                app.assistant_chat.push_system(tr!("Settings taken over from mslicer"));
            }
            // ORSA (D4): Text der einmaligen Druckerrückfrage
            app.state.printer_ui.from_mslicer = migrated || system::legacy_config_exists();

            STARTED.store(true, Ordering::Relaxed);
            Ok(Box::new(app))
        }),
    );
    if let Err(err) = started {
        tracing::error!("Starting the user interface failed: {err}");
        startup_failed(&err.to_string());
        std::process::exit(1);
    }

    Ok(())
}

/// ORSA: Fähigkeiten, ohne die die Arbeitsfläche nicht läuft (Drahtgitter, Push-Konstanten der
/// Schichtvorschau, Flächenindex im Modell-Shader).
fn required_features() -> Features {
    Features::POLYGON_MODE_LINE | Features::PUSH_CONSTANTS | Features::SHADER_PRIMITIVE_INDEX
}

fn device_descriptor(adapter: &Adapter, max_buffer_size: u64) -> DeviceDescriptor<'static> {
    let limits = adapter.limits();
    let adapter_max_buffer =
        (limits.max_buffer_size).min(limits.max_storage_buffer_binding_size as u64);
    let max_buffer_size = max_buffer_size.min(adapter_max_buffer); // todo: always use adapter maximum?

    DeviceDescriptor {
        label: None,
        required_features: required_features(),
        required_limits: Limits {
            max_buffer_size,
            max_storage_buffer_binding_size: max_buffer_size as u32,
            max_color_attachment_bytes_per_sample: 24,
            max_push_constant_size: 4,
            ..Limits::default()
        },
        ..Default::default()
    }
}

/// ORSA: Grafikadapter wählen, der alles Nötige kann (Fähigkeiten, Grenzen, Compute-Shader,
/// Fenster-Oberfläche) – Grafikkarte vor virtueller und Software-Grafik (z. B. WARP unter
/// Windows, wenn eine VM keine DX12-Grafik bietet). Bei Gleichstand gilt die Reihenfolge von wgpu.
fn select_adapter(
    adapters: &[Adapter],
    surface: Option<&wgpu::Surface<'_>>,
    max_buffer_size: u64,
) -> Result<Adapter, String> {
    let rank = |kind: DeviceType| match kind {
        DeviceType::DiscreteGpu => 0,
        DeviceType::IntegratedGpu => 1,
        DeviceType::VirtualGpu => 2,
        DeviceType::Other => 3,
        DeviceType::Cpu => 4,
    };

    let mut usable = Vec::new();
    for adapter in adapters {
        let info = adapter.get_info();
        let mut problems = Vec::new();
        let missing = required_features() - adapter.features();
        if !missing.is_empty() {
            problems.push(format!("missing features {missing:?}"));
        }
        let required = device_descriptor(adapter, max_buffer_size).required_limits;
        required.check_limits_with_fail_fn(&adapter.limits(), false, |name, wanted, allowed| {
            problems.push(format!("limit {name}: needs {wanted}, has {allowed}"))
        });
        if !(adapter.get_downlevel_capabilities().flags).contains(DownlevelFlags::COMPUTE_SHADERS) {
            problems.push("no compute shaders".into());
        }
        if surface.is_some_and(|surface| !adapter.is_surface_supported(surface)) {
            problems.push("cannot present to the window".into());
        }

        let name = format!("{} ({:?}, {:?})", info.name, info.backend, info.device_type);
        if problems.is_empty() {
            info!("Graphics adapter {name}: usable");
            usable.push((rank(info.device_type), adapter));
        } else {
            info!("Graphics adapter {name}: not usable, {}", problems.join(", "));
        }
    }

    usable.sort_by_key(|(rank, _)| *rank);
    (usable.first().map(|(_, adapter)| (*adapter).clone())).ok_or_else(|| {
        let names = (adapters.iter())
            .map(|a| format!("{} ({:?})", a.get_info().name, a.get_info().backend))
            .collect::<Vec<_>>();
        format!(
            "No graphics adapter with Vulkan, DirectX 12 or Metal and the required features \
             (found: {})",
            if names.is_empty() { "none".into() } else { names.join(", ") }
        )
    })
}

/// ORSA: Start fehlgeschlagen – Fehlerdialog mit Grund und Protokollpfad (unter Windows gibt es
/// keine Konsole, sonst endete der Start spurlos).
fn startup_failed(error: &str) {
    let log = (system::config_dir_path().map(|dir| dir.join("latest.log")))
        .unwrap_or_else(|_| Path::new("latest.log").to_path_buf());
    let description = [
        tr!("The graphics output could not be set up. ORSA needs a graphics card with Vulkan, DirectX 12 or Metal.").to_string(),
        tr!("Error: {}").replace("{}", error.trim()),
        tr!("Log file: {}").replace("{}", &log.display().to_string()),
    ]
    .join("\n\n");
    MessageDialog::new()
        .set_level(MessageLevel::Error)
        .set_title(tr!("ORSA could not start"))
        .set_description(description)
        .set_buttons(MessageButtons::Ok)
        .show();
}
