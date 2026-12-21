//! ORSA: Update-Prüfung gegen die GitHub-Releases von ORSA – nur mit Einwilligung.
//!
//! Gesendet wird ein einfaches HTTPS-GET an [`LATEST_RELEASE_API`] mit `User-Agent: ORSA` und
//! `Accept: application/vnd.github+json`, sonst nichts (keine Version, kein Betriebssystem).
//! Fehler, Zeitüberschreitung oder Ratenbegrenzung bleiben still (nur im Protokoll).

use std::{cell::Cell, cmp::Ordering, time::Duration};

use chrono::{DateTime, Utc};
use egui::{Grid, RichText};
use serde::Deserialize;
use tracing::{debug, info};

use crate::{
    ORSA_VERSION,
    core::{App, config::ui::UiConfig},
    interface::popup::{Popup, PopupIcon, dialog_buttons},
    task::{PollResult, Task, TaskApp, thread::TaskThread},
};

/// Neueste veröffentlichte Version (ohne Entwürfe und Vorabversionen).
pub const LATEST_RELEASE_API: &str = "https://api.github.com/repos/vincentfuhler/orsa/releases/latest";
/// Release-Seite, falls die Antwort keine (passende) `html_url` enthält.
pub const RELEASES_PAGE: &str = "https://github.com/vincentfuhler/orsa/releases/latest";
/// Nur Links in dieses Repository werden aus der Antwort übernommen.
const RELEASE_LINK_PREFIX: &str = "https://github.com/vincentfuhler/orsa/";
const USER_AGENT: &str = "ORSA";
const TIMEOUT: Duration = Duration::from_secs(10);

pub struct UpdateCheck {
    handle: TaskThread<CheckResult>,
}

/// Ausschnitt aus der GitHub-Antwort.
#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

/// Gefundene neuere ORSA-Version.
#[derive(Debug, PartialEq)]
struct Available {
    /// `x.y.z`
    version: String,
    url: String,
}

enum CheckResult {
    UpToDate,
    Outdated(Available),
    Failed,
}

impl UpdateCheck {
    pub fn new(app: &App) -> Self {
        let ignore = app.config.ui.ignore_update.clone();
        let handle = TaskThread::spawn(move || match fetch_latest() {
            Ok(release) => match evaluate(&release, ORSA_VERSION, ignore.as_deref()) {
                Some(available) => CheckResult::Outdated(available),
                None => CheckResult::UpToDate,
            },
            Err(err) => {
                debug!("ORSA update check failed: {err}");
                CheckResult::Failed
            }
        });

        Self { handle }
    }
}

fn fetch_latest() -> anyhow::Result<Release> {
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .user_agent(USER_AGENT)
        .build()
        .new_agent();
    let response = agent
        .get(LATEST_RELEASE_API)
        .header("Accept", "application/vnd.github+json")
        .call()?;
    Ok(serde_json::from_reader(response.into_body().into_reader())?)
}

/// Neuere Version als `current`? `None` bei gleicher/älterer Version, unlesbarem Tag,
/// Entwurf/Vorabversion oder wenn der Nutzer genau diese Version ausgeblendet hat.
fn evaluate(release: &Release, current: &str, ignore: Option<&str>) -> Option<Available> {
    if release.draft || release.prerelease {
        return None;
    }
    let latest = tag_version(&release.tag_name)?;
    if semver_cmp(current, &latest) != Some(Ordering::Less) {
        return None;
    }
    if ignore == Some(latest.as_str()) {
        info!("ORSA update {latest} available, ignored due to user preference.");
        return None;
    }
    let url = release
        .html_url
        .as_deref()
        .filter(|url| url.starts_with(RELEASE_LINK_PREFIX))
        .unwrap_or(RELEASES_PAGE)
        .to_owned();
    Some(Available { version: latest, url })
}

/// Release-Tag `orsa-v1.2.3` (auch `v1.2.3` oder `1.2.3`) → `1.2.3`; sonst `None`.
fn tag_version(tag: &str) -> Option<String> {
    let tag = tag.trim();
    let version = tag
        .strip_prefix("orsa-v")
        .or_else(|| tag.strip_prefix('v'))
        .unwrap_or(tag);
    let parts: Vec<&str> = version.split('.').collect();
    (parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.parse::<u32>().is_ok()))
        .then(|| version.to_owned())
}

impl Task for UpdateCheck {
    fn poll(&mut self, app: &mut TaskApp) -> PollResult {
        self.handle.poll_ignore_err().into_poll_result(|result| {
            if let CheckResult::Failed = result {
                return PollResult::complete();
            }
            if let CheckResult::Outdated(available) = result {
                app.popup
                    .open(Popup::new(tr!("Update Available"), move |app, ui| {
                        Grid::new(ui.id().with("grid"))
                            .num_columns(2)
                            .show(ui, |ui| {
                                let icon = PopupIcon::Info;
                                ui.label(
                                    RichText::new(icon.as_char()).size(30.0).color(icon.color()),
                                );
                                ui.vertical(|ui| {
                                    ui.label(
                                        tr!("A new version of ORSA is available: v{new} (installed: v{current}).")
                                            .replace("{new}", &available.version)
                                            .replace("{current}", ORSA_VERSION),
                                    );
                                    ui.hyperlink_to(tr!("Release notes and download"), &available.url);
                                });
                                ui.end_row();
                            });
                        ui.add_space(5.0);

                        let close = Cell::new(false);
                        dialog_buttons(
                            ui,
                            [
                                (tr!("Close"), &mut || close.set(true)),
                                (tr!("Skip This Version"), &mut || {
                                    app.config.ui.ignore_update = Some(available.version.clone());
                                    close.set(true);
                                }),
                            ],
                            0,
                        );

                        close.get()
                    }));
            }

            app.config.ui.last_update_check = Some(Utc::now());
            PollResult::complete()
        })
    }
}

/// Ist eine Prüfung fällig? Ohne Einwilligung (oder bei „Nie“) nie.
fn update_check_due(ui: &UiConfig, now: DateTime<Utc>) -> bool {
    let freq = ui.effective_update_check();
    let Some(interval) = freq.as_duration() else {
        return false;
    };
    match ui.last_update_check {
        Some(last) => last + interval < now,
        None => true,
    }
}

pub fn update_check_if_scheduled(app: &mut App) {
    if update_check_due(&app.config.ui, Utc::now()) {
        app.tasks.add(UpdateCheck::new(app));
    }
}

/// Returns how `a` compares to `b` using semver semantics (`x.y.z`, numeric parts only).
fn semver_cmp(a: &str, b: &str) -> Option<Ordering> {
    let (a, b) = (a.split('.'), b.split('.'));

    for (a, b) in a.zip(b).take(3) {
        let (a, b) = (a.parse::<u32>().ok()?, b.parse::<u32>().ok()?);
        match a.cmp(&b) {
            Ordering::Equal => {}
            other => return Some(other),
        }
    }

    Some(Ordering::Equal)
}

#[cfg(test)]
mod test {
    use std::cmp::Ordering;

    use chrono::{Duration, Utc};

    use super::*;
    use crate::core::config::ui::UpdateCheckFrequency;

    fn release(tag: &str, url: Option<&str>) -> Release {
        Release { tag_name: tag.into(), html_url: url.map(Into::into), draft: false, prerelease: false }
    }

    #[test]
    fn semver() {
        assert_eq!(semver_cmp("1.2.3", "2.0.0"), Some(Ordering::Less));
        assert_eq!(semver_cmp("1.12", "1.2"), Some(Ordering::Greater));
        assert_eq!(semver_cmp("1.1.0", "1.1.0"), Some(Ordering::Equal));
        assert_eq!(semver_cmp("0.2.0", "0.10.0"), Some(Ordering::Less));
    }

    #[test]
    fn tag_versions() {
        assert_eq!(tag_version("orsa-v0.2.1").as_deref(), Some("0.2.1"));
        assert_eq!(tag_version("v1.0.0").as_deref(), Some("1.0.0"));
        assert_eq!(tag_version("0.3.0").as_deref(), Some("0.3.0"));
        for bad in ["orsa-v", "orsa-vfoo", "orsa-v0.2", "orsa-v0.2.1.4", "orsa-v0.2.x", "orsa-v0.3.0-rc1", "release-1", ""] {
            assert_eq!(tag_version(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn newer_release_is_reported() {
        let url = "https://github.com/vincentfuhler/orsa/releases/tag/orsa-v0.2.1";
        let found = evaluate(&release("orsa-v0.2.1", Some(url)), "0.2.0", None).unwrap();
        assert_eq!(found, Available { version: "0.2.1".into(), url: url.into() });
        // fehlende oder fremde Links → Release-Seite von ORSA
        let found = evaluate(&release("orsa-v0.3.0", None), "0.2.0", None).unwrap();
        assert_eq!(found.url, RELEASES_PAGE);
        let found = evaluate(&release("orsa-v0.3.0", Some("https://example.com/x")), "0.2.0", None).unwrap();
        assert_eq!(found.url, RELEASES_PAGE);
    }

    #[test]
    fn equal_older_malformed_ignored() {
        assert_eq!(evaluate(&release("orsa-v0.2.0", None), "0.2.0", None), None);
        assert_eq!(evaluate(&release("orsa-v0.1.9", None), "0.2.0", None), None);
        assert_eq!(evaluate(&release("orsa-vnext", None), "0.2.0", None), None);
        // „Diese Version überspringen“ gilt genau für diese Version
        assert_eq!(evaluate(&release("orsa-v0.2.1", None), "0.2.0", Some("0.2.1")), None);
        assert!(evaluate(&release("orsa-v0.2.2", None), "0.2.0", Some("0.2.1")).is_some());
        // Vorabversionen und Entwürfe nie
        let mut pre = release("orsa-v0.9.0", None);
        pre.prerelease = true;
        assert_eq!(evaluate(&pre, "0.2.0", None), None);
    }

    #[test]
    fn github_response_parses() {
        let json = r#"{"tag_name":"orsa-v0.2.1","html_url":"https://github.com/vincentfuhler/orsa/releases/tag/orsa-v0.2.1",
            "draft":false,"prerelease":false,"published_at":"2026-12-01T10:00:00Z","assets":[]}"#;
        let release: Release = serde_json::from_str(json).unwrap();
        assert_eq!(evaluate(&release, "0.2.0", None).unwrap().version, "0.2.1");
    }

    /// Ohne Einwilligung keine Anfrage – egal welche Häufigkeit gespeichert ist.
    #[test]
    fn no_request_without_consent() {
        let now = Utc::now();
        let mut ui = UiConfig::default();
        for freq in UpdateCheckFrequency::ALL {
            ui.update_check = freq;
            assert!(!update_check_due(&ui, now));
        }
        ui.update_check = UpdateCheckFrequency::EveryLaunch;
        ui.last_update_check = Some(now - Duration::days(30));
        assert!(!update_check_due(&ui, now));
    }

    #[test]
    fn due_with_consent_by_frequency() {
        let now = Utc::now();
        let mut ui = UiConfig::default();
        ui.set_update_consent(true);
        assert!(update_check_due(&ui, now), "noch nie geprüft");
        ui.last_update_check = Some(now - Duration::hours(2));
        assert!(!update_check_due(&ui, now), "täglich, vor 2 h geprüft");
        ui.last_update_check = Some(now - Duration::hours(25));
        assert!(update_check_due(&ui, now));
        ui.set_update_check(UpdateCheckFrequency::EveryLaunch);
        ui.last_update_check = Some(now - Duration::seconds(1));
        assert!(update_check_due(&ui, now));
        ui.set_update_check(UpdateCheckFrequency::Never);
        assert!(!update_check_due(&ui, now));
    }

    #[test]
    fn no_custom_headers_and_no_mslicer_server() {
        let src = include_str!("update_check.rs");
        let code = &src[..src.find("#[cfg(test)]").unwrap()];
        assert!(!code.contains(concat!("mslicer", ".com")));
        assert_eq!(code.matches(".header(").count(), 1, "nur Accept");
        for header in ["\"Version\"", "\"Check-Freq\"", "\"Operating-System\""] {
            assert!(!code.contains(header), "{header}");
        }
    }
}
