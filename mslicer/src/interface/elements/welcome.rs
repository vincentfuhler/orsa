use egui::{
    Color32, Context, Frame, Id, Image, ImageSource, Modal, RichText, Widget, include_image,
};
use egui_phosphor::regular::INFO;

use crate::{VERSION, core::App, interface::components::button_row};

#[cfg(orsa_icon)]
const LOGO: ImageSource = include_image!("../../../assets/orsa/orsa-256.png");
#[cfg(not(orsa_icon))]
const LOGO: ImageSource = include_image!("../../../../dist/icon.png");
const BACKGROUND_TINT: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 100);

const DESCRIPTION: &str = "Welcome to ORSA – Open Resin Slicing Assistant: a slicer for MSLA resin printers with a built-in AI assistant.";
const BASED_ON: &str = "ORSA is based on mslicer by Connor Slade (GPL-3.0), a high-performance, open-source slicer for MSLA resin printers.";
const NOT_AFFILIATED: &str = "ORSA is not affiliated with Anthropic. The assistant uses your own Claude subscription.";
const UPDATE_CHECK_TIP: &str =
    "You can disable or customize the check frequency in Workspace panel later.";

const GITHUB_LINK: &str = "https://github.com/connorslade/mslicer";
const HOMEPAGE_LINK: &str = "https://mslicer.com";
const GETTING_STARTED_LINK: &str = "https://mslicer.com/docs/getting-started";

pub fn ui(app: &mut App, ctx: &Context) {
    if !app.config.ui.about {
        return;
    }

    let modal = Modal::new(Id::new("about"))
        .backdrop_color(BACKGROUND_TINT)
        .frame(Frame::window(&ctx.style()))
        .show(ctx, |ui| {
            ui.set_width(400.0);

            ui.vertical_centered(|ui| {
                Image::new(LOGO).max_width(80.0).ui(ui);
                ui.heading(format!("ORSA v{VERSION}"));
                ui.label(RichText::new("Open Resin Slicing Assistant").weak());
            });
            ui.separator();

            ui.label(crate::i18n::tr(DESCRIPTION));
            ui.add_space(5.0);
            ui.label(crate::i18n::tr(BASED_ON));
            ui.add_space(5.0);
            ui.label(RichText::new(crate::i18n::tr(NOT_AFFILIATED)).weak());
            ui.add_space(5.0);

            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;

                ui.label(tr!("Source code of mslicer is available on Github at "));
                ui.hyperlink_to(tr!("@connorslade/mslicer"), GITHUB_LINK)
                    .on_hover_text(crate::i18n::tr(GITHUB_LINK));
                ui.label(tr!(" and documentation is available at "));
                ui.hyperlink_to("mslicer.com", HOMEPAGE_LINK)
                    .on_hover_text(crate::i18n::tr(HOMEPAGE_LINK));
                ui.label(".");
            });

            ui.add_space(5.0);
            ui.horizontal(|ui| {
                let mut check_enabled = app.config.ui.update_check.enabled();
                if ui
                    .checkbox(&mut check_enabled, tr!("Check for Updates on Startup"))
                    .changed()
                {
                    app.config.ui.update_check.toggle();
                }
                ui.label(crate::i18n::tr(INFO)).on_hover_text(crate::i18n::tr(UPDATE_CHECK_TIP));
            });

            ui.add_space(5.0);
            button_row(
                ui,
                [
                    (tr!("Continue"), &mut || app.config.ui.about = false),
                    (tr!("mslicer Getting Started Guide"), &mut || {
                        let _ = open::that_detached(GETTING_STARTED_LINK);
                    }),
                ],
            );
        });

    if ctx.input(|i| !i.keys_down.is_empty()) || modal.should_close() {
        app.config.ui.about = false;
    }
}
