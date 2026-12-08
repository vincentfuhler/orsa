use std::{collections::HashMap, fs, net::Ipv4Addr, str::FromStr, sync::Arc, time::Duration};

use chrono::{DateTime, Utc};
use clone_macro::clone;
use common::{misc::human_duration, slice::format::RasterFormat, units::Miliseconds};
use const_format::concatcp;
use egui::{
    Align, CollapsingHeader, ComboBox, Context, DragValue, FontSelection, Label, Layout,
    OutputCommand, ProgressBar, RichText, Separator, Spinner, Style, TextEdit, TextStyle, Ui,
    Widget, WidgetText, text::LayoutJob, vec2,
};
use egui_phosphor::regular::{
    COPY, NETWORK, PAUSE, PLAY, PLUGS, PRINTER, STOP, TRASH_SIMPLE, UPLOAD_SIMPLE,
};
use notify_rust::Notification;
use remote_print::{
    TIMEOUT_S,
    client::{Client, PrintState, TransferState},
};
use rfd::FileDialog;
use tracing::{info, warn};

use crate::{
    core::{App, config::peripherals::ContentType, state::RemotePrintConnectStatus},
    interface::{
        components::grid,
        popup::{Popup, PopupIcon},
    },
    task::{PrinterConnect, PrinterScan, Webhook},
};

const PRINTER_READY_TIP: &str = "Upload a file here or send directly from the sliced panel.";
const PORTS_DESCRIPTION: &str = "The default service ports can be changed while remote print is disabled. Zero means a random port will be picked.";
const WEBHOOK_DESCRIPTION: &str =
    "Once a print is finished, a webhook (HTTP POST) can be sent to a service of your choice.";
const INVALID_FORMAT_MESSAGE: &str = "Unrecognized file format. Only .goo and .ctb are supported.";

enum Action {
    Remove,
    UploadFile,
    Pause,
    Resume,
    Stop,
}

impl Action {
    fn schedule(self, client: &Client, map: &mut HashMap<String, Action>) {
        map.insert(client.mainboard.clone(), self);
    }
}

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

            if completion.alert {
                Notification::new()
                    .summary(tr!("Print Complete"))
                    .body(&format!(
                        "Printer `{}` has finished printing `{file}`.",
                        client.name
                    ))
                    .show()
                    .unwrap();
            }

            let webhook = &completion.webhook;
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

pub fn ui(app: &mut App, ui: &mut Ui, ctx: &Context) {
    if !app.remote_print.is_initialized() {
        ui.heading(tr!("Initialization"));
        ui.label(tr!("Remote print services have not been initialized. This feature is disabled by default for security reasons."));
        ui.add_space(8.0);

        ui.vertical_centered(|ui| {
            if ui.button(cat!(NETWORK, tr!(" Initialize"))).clicked() {
                initialize(app);
            }
        });
    } else {
        let mut action = HashMap::new();

        ui.heading(tr!("Printers"));
        let clients = app.remote_print.clients();
        (clients.is_empty()).then(|| ui.label(tr!("No printers have been added yet.")));

        for client in clients.iter() {
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                let width = ui
                    .horizontal(|ui| {
                        (ui.button(crate::i18n::tr(TRASH_SIMPLE)).on_hover_text(tr!("Delate")).clicked())
                            .then(|| Action::Remove.schedule(client, &mut action));

                        ui.add_enabled_ui(client.can_transfer(), |ui| {
                            (ui.button(crate::i18n::tr(UPLOAD_SIMPLE)).on_hover_text(tr!("Upload")).clicked())
                                .then(|| Action::UploadFile.schedule(client, &mut action));
                        });
                    })
                    .response
                    .rect
                    .width();

                CollapsingHeader::new(printer_section_name(client))
                    .default_open(true)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width() + width);

                        let mut separator_needed = true;
                        match &client.print {
                            PrintState::None => match &client.transfer {
                                TransferState::None => {
                                    // todo: allow printing previously uploaded files or manual file entry???
                                    ui.label(tr!("Ready."));
                                    ui.weak(crate::i18n::tr(PRINTER_READY_TIP));
                                }
                                TransferState::Complete { file } => {
                                    let mb = &client.mainboard;
                                    (ui.button(cat!(PRINTER, tr!(" Print"))).clicked())
                                        .then(|| app.remote_print.print(mb, file).unwrap());
                                    status_line(ui, tr!("Upload of "), file, tr!(" successful."));
                                }
                                _ => separator_needed = false,
                            },
                            PrintState::Printing { base } => {
                                ui.horizontal(|ui| {
                                    (ui.button(cat!(PAUSE, tr!(" Pause"))).clicked())
                                        .then(|| Action::Pause.schedule(client, &mut action));
                                    (ui.button(cat!(STOP, tr!(" Stop"))).clicked())
                                        .then(|| Action::Stop.schedule(client, &mut action));
                                });

                                if base.duration_estimate != 0 {
                                    let eta = human_duration(Miliseconds::new(
                                        base.duration_estimate.saturating_sub(base.elapsed) as f32,
                                    ));

                                    let suffix = format!(", {eta} remaining.");
                                    status_line(ui, tr!("Printing "), &base.file, &suffix);
                                } else {
                                    status_line(ui, tr!("Printing "), &base.file, "");
                                }

                                ProgressBar::new(base.layer as f32 / base.total_layers as f32)
                                    .text(format!("{} / {}", base.layer, base.total_layers))
                                    .desired_width(ui.available_width())
                                    .ui(ui);
                            }
                            PrintState::Stopped {
                                base, pause: true, ..
                            } => {
                                (ui.button(cat!(PLAY, tr!(" Resume"))).clicked())
                                    .then(|| Action::Resume.schedule(client, &mut action));
                                status_line(ui, tr!("Paused printing of "), &base.file, ".");
                            }
                            PrintState::Stopped {
                                base, pause: false, ..
                            }
                            | PrintState::Error { base } => {
                                status_line(ui, tr!("Printing of "), &base.file, tr!(" interrupted."));
                            }
                            PrintState::Complete { file, duration, .. } => {
                                let print_time = human_duration(Miliseconds::new(*duration as f32));
                                let suffix = format!(" in {print_time}.");
                                status_line(ui, tr!("Finished printing "), file, &suffix);
                            }
                        }

                        match &client.transfer {
                            TransferState::Transferring {
                                file,
                                size,
                                downloaded,
                            } => {
                                separator_needed.then(|| ui.separator());
                                status_line(ui, tr!("Transferring "), file, ".");
                                ProgressBar::new(*downloaded as f32 / *size as f32)
                                    .desired_width(ui.available_width())
                                    .show_percentage()
                                    .animate(true)
                                    .ui(ui);
                            }
                            TransferState::Checking {
                                file,
                                size,
                                checked,
                            } => {
                                separator_needed.then(|| ui.separator());
                                status_line(ui, tr!("Verifying "), file, ".");
                                ProgressBar::new(*checked as f32 / *size as f32)
                                    .desired_width(ui.available_width())
                                    .show_percentage()
                                    .animate(true)
                                    .ui(ui);
                            }
                            TransferState::Failed { file } => {
                                separator_needed.then(|| ui.separator());
                                status_line(ui, tr!("Failed to upload "), file, ".");
                            }
                            _ => {}
                        }
                    });
            });
        }

        ui.add_space(8.0);
        ui.heading(tr!("Add Printer"));
        ui.label(tr!("Only Chitu mainboard printers are supported."));

        if app.state.remote_print_connecting != RemotePrintConnectStatus::None {
            ui.horizontal(|ui| {
                ui.add(Spinner::new());
                match app.state.remote_print_connecting {
                    RemotePrintConnectStatus::Connecting => {
                        ui.label(tr!("Connecting to printer…"));
                    }
                    RemotePrintConnectStatus::Scanning => {
                        ui.label(tr!("Scanning for printers…"));
                    }
                    _ => {}
                };
            });
        }

        ui.add_enabled_ui(
            app.state.remote_print_connecting == RemotePrintConnectStatus::None,
            |ui| {
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    let scan = ui.button(cat!(NETWORK, tr!(" Scan")));
                    let height = scan.rect.height();
                    if scan.clicked() {
                        app.state.remote_print_connecting = RemotePrintConnectStatus::Scanning;
                        app.tasks.add(PrinterScan::new(
                            &app.remote_print,
                            app.config.remote_print.broadcast_address,
                        ));
                    }

                    ui.add_sized(vec2(2.0, height), Separator::default());
                    if ui.button(cat!(PLUGS, tr!(" Connect"))).clicked() {
                        if let Ok(address) = Ipv4Addr::from_str(&app.state.working_address) {
                            app.state.remote_print_connecting =
                                RemotePrintConnectStatus::Connecting;
                            app.tasks
                                .add(PrinterConnect::new(&app.remote_print, address));
                        } else {
                            let body = format!(
                                "The entered address `{}` is invalid.",
                                app.state.working_address,
                            );
                            Popup::simple(tr!("Remote Print Error"), PopupIcon::Error, body)
                                .open(&mut app.popup);
                            app.state.working_address.clear();
                        }
                    }

                    ui.add_sized(
                        vec2(ui.available_width(), height),
                        TextEdit::singleline(&mut app.state.working_address)
                            .hint_text("192.168.1.233")
                            .desired_width(ui.available_width()),
                    );
                });
            },
        );

        for (c, action) in action.into_iter() {
            if let Err(e) = match action {
                Action::Remove => app.remote_print.remove_printer(&c),
                Action::UploadFile => {
                    upload_file(app, c);
                    Ok(())
                }
                Action::Pause => app.remote_print.pause_print(&c),
                Action::Resume => app.remote_print.resume_print(&c),
                Action::Stop => app.remote_print.stop_print(&c),
            } {
                warn!("Failed to execute action: {e:?}");
            }
        }
    }

    ui.add_space(8.0);
    if app.remote_print.is_initialized() {
        ui.button(cat!(STOP, tr!(" Disable Remote Print")))
            .clicked()
            .then(|| app.remote_print.shutdown());
        ui.add_space(8.0);
    }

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
                    ui.add_enabled(!initialized, DragValue::new(port));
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
            ui.label(tr!("Event"));
            ComboBox::from_id_salt("event")
                .selected_text([tr!("Never"), tr!("Print Completion")][webhook.enabled as usize])
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut webhook.enabled, false, tr!("Never"));
                    ui.selectable_value(&mut webhook.enabled, true, tr!("Print Completion"));
                });
            ui.end_row();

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

        ui.checkbox(&mut config.alert_completion, tr!("Send toast on print complete"));

        ui.checkbox(&mut config.init_at_startup, tr!("Initialize at startup"));

        let last_status_proxy = config.status_proxy;
        ui.checkbox(&mut config.status_proxy, tr!("Enable HTTP status proxy"));

        if app.remote_print.is_initialized() && last_status_proxy != config.status_proxy {
            app.remote_print.http.set_proxy_enabled(config.status_proxy);
        }

        let last_timeout = config.timeout;
        ui.horizontal(|ui| {
            ui.add(
                DragValue::new(&mut config.timeout)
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
fn upload_file(app: &mut App, mainboard_id: String) {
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
    }
}

fn status_line(ui: &mut Ui, pre: &str, file: &str, post: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.label(pre);

        let size = WidgetText::from(post)
            .into_galley(ui, None, f32::INFINITY, TextStyle::Body)
            .size();

        let remaining = vec2(ui.available_width() - size.x, size.y);
        ui.allocate_ui(remaining, |ui| {
            Label::new(RichText::new(file).monospace())
                .truncate()
                .ui(ui)
        });

        ui.label(post);
    });
}

fn printer_section_name(client: &Client) -> LayoutJob {
    let mut job = LayoutJob::default();
    RichText::new(&client.name).strong().append_to(
        &mut job,
        &Style::default(),
        FontSelection::Default,
        Align::Min,
    );
    RichText::new(format!(" ({})", client.mainboard))
        .monospace()
        .append_to(
            &mut job,
            &Style::default(),
            FontSelection::Default,
            Align::Min,
        );

    let last_update = DateTime::from_timestamp(client.last_update, 0).unwrap();
    if (Utc::now() - last_update).num_seconds() > TIMEOUT_S {
        RichText::new(concatcp!("  ", PLUGS)).strong().append_to(
            &mut job,
            &Style::default(),
            FontSelection::Default,
            Align::Min,
        );
    }

    job
}
