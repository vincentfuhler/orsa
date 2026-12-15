use std::{fs, net::Ipv4Addr, str::FromStr, sync::Arc, time::Duration};

use clone_macro::clone;
use common::slice::format::RasterFormat;
use egui::{ComboBox, Context, OutputCommand, Ui};
use egui_phosphor::regular::COPY;
use notify_rust::Notification;
use remote_print::client::Client;
use rfd::FileDialog;
use tracing::info;

use crate::{
    core::{App, config::peripherals::ContentType, state::RemotePrintConnectStatus},
    interface::{
        components::grid,
        popup::{Popup, PopupIcon},
    },
    task::{PrinterConnect, PrinterScan, Webhook},
};

const PORTS_DESCRIPTION: &str = "The default service ports can be changed while remote print is disabled. Zero means a random port will be picked.";
const WEBHOOK_DESCRIPTION: &str =
    "Once a print is finished, a webhook (HTTP POST) can be sent to a service of your choice.";
const INVALID_FORMAT_MESSAGE: &str = "Unrecognized file format. Only .goo and .ctb are supported.";

pub(crate) fn initialize(app: &mut App) {
    let config = &app.config.remote_print;
    let sender = app.tasks.sender();
    let timeout = Duration::from_secs_f32(config.timeout);
    let status_proxy = config.status_proxy;
    let ports = (config.udp_port, config.mqtt_port, config.http_port);
    let callback = clone!(
        [{ app.state.shared_webhook } as completion],
        move |client: &Client| {
            let file = client.print.file_name().unwrap_or_default();

            if completion.alert.load(std::sync::atomic::Ordering::Relaxed) {
                Notification::new()
                    .summary(tr!("Print Complete"))
                    .body(&format!(
                        "Printer `{}` has finished printing `{file}`.",
                        client.name
                    ))
                    .show()
                    .unwrap();
            }

            let webhook = completion.webhook.lock().unwrap().clone();
            if webhook.enabled {
                let body = (webhook.body)
                    .replace("%file%", file)
                    .replace("%printer%", &client.name);
                let task = Webhook::new(&webhook.url, body, webhook.content_type);
                sender.send(Box::new(task)).unwrap();
            }
        }
    );

    app.remote_print.init(ports, timeout, callback).unwrap();
    app.remote_print.http.set_proxy_enabled(status_proxy);
}

/// mslicer-ai: Suchen, Verbinden, Hochladen und Drucksteuerung liegen im Menüband (Reiter Drucken).
pub(crate) fn scan(app: &mut App) {
    app.state.remote_print_connecting = RemotePrintConnectStatus::Scanning;
    app.tasks.add(PrinterScan::new(
        &app.remote_print,
        app.config.remote_print.broadcast_address,
    ));
}

/// Verbindet mit der Adresse in `app.state.working_address`; `true`, wenn der Versuch startet.
pub(crate) fn connect(app: &mut App) -> bool {
    if let Ok(address) = Ipv4Addr::from_str(app.state.working_address.trim()) {
        app.state.remote_print_connecting = RemotePrintConnectStatus::Connecting;
        app.tasks.add(PrinterConnect::new(&app.remote_print, address));
        true
    } else {
        let body = format!("The entered address `{}` is invalid.", app.state.working_address);
        Popup::simple(tr!("Remote Print Error"), PopupIcon::Error, body).open(&mut app.popup);
        app.state.working_address.clear();
        false
    }
}

/// mslicer-ai: Dienste, Webhook und Konfiguration des Netzwerkdrucks (Einstellungsfenster).
pub(crate) fn network_settings(app: &mut App, ui: &mut Ui, ctx: &Context) {
    ui.collapsing(tr!("Services"), |ui| {
        ui.label(crate::i18n::tr(PORTS_DESCRIPTION));
        let initialized = app.remote_print.is_initialized();

        let (mut mqtt, mut http, mut udp) = (&mut 0, &mut 0, &mut 0);
        if app.remote_print.is_initialized() {
            let ports = app.remote_print.v1.ports();
            *udp = app.remote_print.udp_port;
            *mqtt = ports.0;
            *http = ports.1;
        } else {
            let cfg = &mut app.config.remote_print;
            mqtt = &mut cfg.mqtt_port;
            http = &mut cfg.http_port;
            udp = &mut cfg.udp_port;
        }

        ui.add_space(8.0);
        grid("ports").show(ui, |ui| {
            for (proto, port) in [(tr!("MQTT"), mqtt), (tr!("HTTP"), http), (tr!("UDP"), udp)] {
                ui.label(proto);
                ui.horizontal(|ui| {
                    ui.add_enabled(!initialized, crate::interface::components::drag_value(port));
                    if initialized && ui.button(crate::i18n::tr(COPY)).clicked() {
                        ctx.send_cmd(OutputCommand::CopyText(port.to_string()));
                    }
                    ui.take_available_width();
                });
                ui.end_row();
            }
        });
    });

    ui.collapsing(tr!("Webhook"), |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(crate::i18n::tr(WEBHOOK_DESCRIPTION));
            ui.label(tr!("In the body, you can use the formatters"));
            ui.code("%file%");
            ui.label(tr!("for the file name and"));
            ui.code("%printer%");
            ui.label(tr!("for the printer name"));
        });
        ui.add_space(16.0);

        let webhook = &mut app.config.remote_print.webhook;
        grid("webhook").show(ui, |ui| {
            ui.label(tr!("Content Type"));
            ComboBox::from_id_salt("content_type")
                .selected_text(webhook.content_type.name())
                .show_ui(ui, |ui| {
                    for content_type in ContentType::ALL {
                        ui.selectable_value(
                            &mut webhook.content_type,
                            *content_type,
                            content_type.name(),
                        );
                    }
                });
            ui.end_row();

            ui.label(tr!("URL"));
            ui.text_edit_singleline(&mut webhook.url);
            ui.end_row();

            ui.label(tr!("Body"));
            ui.text_edit_singleline(&mut webhook.body);
            ui.end_row();
        });
    });

    ui.collapsing(tr!("Config"), |ui| {
        let config = &mut app.config.remote_print;

        ui.checkbox(&mut config.init_at_startup, tr!("Initialize at startup"));

        let last_status_proxy = config.status_proxy;
        ui.checkbox(&mut config.status_proxy, tr!("Enable HTTP status proxy"));

        if app.remote_print.is_initialized() && last_status_proxy != config.status_proxy {
            app.remote_print.http.set_proxy_enabled(config.status_proxy);
        }

        let last_timeout = config.timeout;
        ui.horizontal(|ui| {
            ui.add(
                crate::interface::components::drag_value(&mut config.timeout)
                    .suffix("s")
                    .max_decimals(1)
                    .speed(0.1)
                    .range(0.1..=60.0),
            );
            ui.label(tr!("Network timeout"));
        });

        if app.remote_print.is_initialized() && last_timeout != config.timeout {
            let duration = Duration::from_secs_f32(config.timeout);
            app.remote_print.set_timeout(duration).unwrap();
        }
    });
}

// TODO:
// - make this async oml
// - uploading other file types might be fine; testing needed
pub(crate) fn upload_file(app: &mut App, mainboard_id: String) {
    if let Some(file) = FileDialog::new()
        .add_filter(tr!("Sliced Model"), &["goo", "ctb"])
        .pick_file()
    {
        let Some(format) = file
            .extension()
            .and_then(|x| x.to_str())
            .and_then(RasterFormat::from_extension)
        else {
            Popup::simple(tr!("Invalid File"), PopupIcon::Error, INVALID_FORMAT_MESSAGE)
                .open(&mut app.popup);
            return;
        };

        info!("Uploading local file {file:?} to printer `{mainboard_id}`");
        let data = Arc::new(fs::read(&file).unwrap());

        let file_name = file.file_name().unwrap().to_string_lossy();
        let file_name = file_name.rsplit_once('.').map(|x| x.0).unwrap_or_default();
        app.remote_print
            .upload(&mainboard_id, data, file_name.to_owned(), format)
            .unwrap();
        app.state.print_exported = true;
    }
}
