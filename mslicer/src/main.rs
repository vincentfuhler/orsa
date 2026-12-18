#![windows_subsystem = "windows"]

use std::{
    env,
    fs::{self, File},
    panic,
    sync::Arc,
    thread,
};

use anyhow::{Context, Result};
use eframe::NativeOptions;
use egui::{Vec2, ViewportBuilder};
use egui_wgpu::{WgpuConfiguration, WgpuSetup, WgpuSetupCreateNew};
use tracing::{info, level_filters::LevelFilter};
use tracing_subscriber::{filter, fmt::layer, layer::SubscriberExt, util::SubscriberInitExt};
use wgpu::{DeviceDescriptor, Features, Limits};

const VERSION: &str = env!("CARGO_PKG_VERSION");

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

fn main() -> Result<()> {
    // Don't print panics on threads that are handled by the task system.
    let old_panic = panic::take_hook();
    panic::set_hook(Box::new(move |panic| {
        if thread::current().name() != Some("task_thread") {
            // ORSA: auch ins Protokoll (latest.log), sonst endet ein Absturz beim Start spurlos
            tracing::error!("Panic: {panic}");
            old_panic(panic);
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
    info!("Starting ORSA v{VERSION} (based on mslicer by Connor Slade)");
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

    eframe::run_native(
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
                wgpu_setup: WgpuSetup::CreateNew(WgpuSetupCreateNew {
                    device_descriptor: Arc::new(move |adapter| {
                        let limits = adapter.limits();
                        let adapter_max_buffer = (limits.max_buffer_size)
                            .min(limits.max_storage_buffer_binding_size as u64);
                        let max_buffer_size = max_buffer_size.min(adapter_max_buffer); // todo: always use adapter maximum?

                        DeviceDescriptor {
                            label: None,
                            required_features: Features::POLYGON_MODE_LINE
                                | Features::PUSH_CONSTANTS
                                | Features::SHADER_PRIMITIVE_INDEX,
                            required_limits: Limits {
                                max_buffer_size,
                                max_storage_buffer_binding_size: max_buffer_size as u32,
                                max_color_attachment_bytes_per_sample: 24,
                                max_push_constant_size: 4,
                                ..Limits::default()
                            },
                            ..Default::default()
                        }
                    }),
                    ..Default::default()
                }),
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

            Ok(Box::new(app))
        }),
    )
    .unwrap();

    Ok(())
}
