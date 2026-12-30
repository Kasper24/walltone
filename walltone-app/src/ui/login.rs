//! Logging in to Steam by scanning a code with a phone.

use super::details::SteamRequest;
use super::{icons, style, App};
use crate::api::{Problem, Stop};
use crate::events::Event;
use crate::steam::login::{Account, Step};
use egui::{pos2, vec2, Color32, Context, Mesh, Rect, Sense, Ui, WidgetInfo, WidgetType};
use qrcode::{EcLevel, QrCode};

/// Where the password store keeps who has logged in.
pub const LOGIN: &str = "steamLogin";
/// The least that scanners want around a code, counted in its own squares.
const QUIET: usize = 4;

/// Open for as long as somebody is logging in.
pub struct Dialog {
    stop: Stop,
    view: View,
    /// What to download afterwards.
    request: Option<SteamRequest>,
}

enum View {
    Waiting,
    Code(Code),
    Scanned,
    Failed(String),
}

/// Rows of squares, some of which are dark.
struct Code {
    width: usize,
    dark: Vec<bool>,
}

impl Code {
    fn new(text: &str) -> Option<Self> {
        let code = QrCode::with_error_correction_level(text, EcLevel::M).ok()?;
        let dark = code.to_colors().into_iter().map(|color| color == qrcode::Color::Dark);
        Some(Self { width: code.width(), dark: dark.collect() })
    }

    /// Always dark on white, because many scanners cannot read it the other way round.
    fn show(&self, ui: &mut Ui) {
        let count = self.width + 2 * QUIET;
        // Squares of whole pixels are sharp.
        let pixels = ui.pixels_per_point();
        let square = (248.0 * pixels / count as f32).floor().max(1.0) / pixels;
        let size = vec2(1.0, 1.0) * square * count as f32;
        let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Image, true, "Code to scan"));
        ui.painter().rect_filled(rect, 10, Color32::WHITE);
        let start = rect.min + vec2(1.0, 1.0) * square * QUIET as f32;
        let start = pos2((start.x * pixels).round(), (start.y * pixels).round()) / pixels;
        let mut mesh = Mesh::default();
        for (index, _) in self.dark.iter().enumerate().filter(|(_, dark)| **dark) {
            let (x, y) = (index % self.width, index / self.width);
            let corner = start + vec2(x as f32, y as f32) * square;
            mesh.add_colored_rect(
                Rect::from_min_size(corner, vec2(square, square)),
                Color32::BLACK,
            );
        }
        ui.painter().add(mesh);
    }
}

/// Who has logged in before. Blocks.
pub fn saved() -> Option<Account> {
    serde_json::from_str(&crate::keys::get(LOGIN).ok()??).ok()
}

impl App {
    /// Who has logged in to Steam. The password store has to be asked before.
    pub fn account(&self) -> Option<Account> {
        let saved = self.keys.get(LOGIN)?.as_ref().ok()?.as_ref()?;
        serde_json::from_str(saved).ok()
    }

    /// Shows a code, and starts the download once somebody has scanned it.
    pub fn log_in(&mut self, request: Option<SteamRequest>) {
        self.close_login();
        let stop = Stop::default();
        self.scan = Some(Dialog { stop: stop.clone(), view: View::Waiting, request });
        let http = self.http.clone();
        self.jobs.run(move |jobs| {
            let result = http.log_in(&stop, &mut |step| {
                jobs.send(Event::LoginStep(stop.clone(), step));
            });
            let result = result.map(|account| {
                let saved = serde_json::to_string(&account).map_err(|e| e.to_string());
                (account, saved.and_then(|saved| crate::keys::set(LOGIN, &saved)).err())
            });
            Event::LoggedIn(stop, result)
        });
    }

    fn close_login(&mut self) -> Option<SteamRequest> {
        let dialog = self.scan.take()?;
        dialog.stop.set();
        dialog.request
    }

    pub fn login_step(&mut self, stop: &Stop, step: Step) {
        // That of a dialog which is closed is set.
        let Some(dialog) = self.scan.as_mut().filter(|_| !stop.is_set()) else { return };
        dialog.view = match step {
            Step::Code(text) => Code::new(&text).map_or_else(
                || View::Failed("Steam sent a code that is too long.".into()),
                View::Code,
            ),
            Step::Scanned => View::Scanned,
        };
    }

    pub fn logged_in(&mut self, stop: &Stop, result: Result<(Account, Option<String>), Problem>) {
        match result {
            Ok((account, problem)) => {
                let request = if stop.is_set() { None } else { self.close_login() };
                self.toast(false, format!("Logged in to Steam as {}.", account.name));
                if let Some(problem) = problem {
                    let text = "You have to log in again after closing Walltone";
                    self.toast(true, format!("{text}. {problem}"));
                }
                self.keys.insert(LOGIN, Ok(serde_json::to_string(&account).ok()));
                if let Some(SteamRequest { item, then }) = request {
                    self.download(&item, then);
                }
            }
            Err(Problem::Stopped) => {}
            Err(Problem::Login(problem) | Problem::Other(problem)) => {
                if let Some(dialog) = self.scan.as_mut().filter(|_| !stop.is_set()) {
                    dialog.view = View::Failed(problem);
                }
            }
        }
    }

    pub fn log_out(&mut self) {
        let Some(account) = self.account() else { return };
        self.keys.insert(LOGIN, Ok(None));
        let http = self.http.clone();
        self.jobs.run(move |_| {
            // It has to be gone from here in any case.
            let removed = crate::keys::set(LOGIN, "");
            let told = http.log_out(&account);
            match (removed, told) {
                (Err(error), _) => Event::Problem(format!("Could not remove the login. {error}")),
                (_, Err(error)) => Event::Problem(format!(
                    "Walltone has forgotten the login, but could not tell Steam ({error}). You \
                     can remove Walltone from the authorized devices of your account there."
                )),
                _ => Event::Done,
            }
        });
    }

    pub fn account_card(&mut self, ui: &mut Ui) {
        if !self.keys.contains_key(LOGIN) {
            self.load_key(LOGIN);
        }
        let (mut log_in, mut log_out) = (false, false);
        style::card(ui, "Steam account", |ui| {
            if self.loading_keys.contains(LOGIN) {
                ui.spinner();
            } else if let Some(account) = self.account() {
                style::row(ui, "Logged in as", |ui| {
                    ui.label(&account.name);
                    log_out = style::button(ui, true, "", "Log out", None).clicked();
                });
            } else {
                ui.weak(
                    "Scan a code with the Steam app on your phone. No password is needed here, \
                     and the login is kept in the password store of your system.",
                );
                ui.add_space(4.0);
                let text = "Log in to Steam";
                log_in = style::primary_button(ui, true, icons::KEY_ROUND, text).clicked();
            }
        });
        if log_in {
            self.log_in(None);
        }
        if log_out {
            self.log_out();
        }
    }

    pub fn login_dialog(&mut self, context: &Context) {
        let Some(dialog) = &self.scan else { return };
        let (mut again, mut close, mut subscribe) = (false, false, false);
        let modal = egui::Modal::new("scan".into()).show(context, |ui| {
            ui.set_width(340.0);
            ui.spacing_mut().item_spacing.y = 12.0;
            ui.vertical_centered(|ui| {
                ui.add_space(8.0);
                ui.heading("Log in to Steam");
                if dialog.request.is_some() {
                    ui.weak("Downloading needs an account that owns Wallpaper Engine.");
                }
                // The buttons stay where they are, whatever is shown above them.
                let space = vec2(ui.available_width(), 252.0);
                let layout = egui::Layout::centered_and_justified(egui::Direction::TopDown);
                let palette = style::palette(ui);
                ui.allocate_ui_with_layout(space, layout, |ui| match &dialog.view {
                    View::Waiting => drop(ui.spinner()),
                    View::Code(code) => code.show(ui),
                    View::Scanned => {
                        let icon = egui::RichText::new(icons::CIRCLE_CHECK).size(72.0);
                        ui.colored_label(palette.success, icon);
                    }
                    // Text would be stretched otherwise.
                    View::Failed(problem) => drop(ui.vertical_centered(|ui| {
                        ui.set_min_height(space.y);
                        ui.add_space(100.0);
                        ui.colored_label(palette.error, problem);
                    })),
                });
                let space = vec2(ui.available_width(), 40.0);
                let layout = egui::Layout::top_down(egui::Align::Center);
                ui.allocate_ui_with_layout(space, layout, |ui| {
                    ui.set_min_height(space.y);
                    match &dialog.view {
                        View::Waiting => drop(ui.weak("Asking Steam for a code…")),
                        View::Code(_) => {
                            ui.label(
                                "Open the Steam app on your phone, tap the shield, and scan this.",
                            );
                        }
                        View::Scanned => drop(ui.label("Now confirm it on your phone.")),
                        View::Failed(_) => {
                            let (icon, text) = (icons::REFRESH_CW, "Get a new code");
                            again = style::primary_button(ui, true, icon, text).clicked();
                        }
                    }
                });
                if dialog.request.is_some() {
                    let about = "Subscribe to it there instead. If Wallpaper Engine is installed \
                                 in Steam, it shows up in your library by itself";
                    let (icon, text) = (icons::EXTERNAL_LINK, "Open in Steam");
                    ui.columns(2, |columns| {
                        let width = Some(columns[0].available_width());
                        let button = style::button(&mut columns[0], true, icon, text, width);
                        subscribe = button.on_hover_text(about).clicked();
                        close = style::button(&mut columns[1], true, "", "Cancel", width).clicked();
                    });
                } else {
                    close = style::button(ui, true, "", "Cancel", None).clicked();
                }
                ui.add_space(8.0);
            });
        });
        if again {
            let request = self.close_login();
            self.log_in(request);
        } else if close || subscribe || modal.should_close() {
            let request = self.close_login().filter(|_| subscribe);
            if let Some(SteamRequest { item, .. }) = request {
                self.visited_steam = true;
                let page = format!("steam://url/CommunityFilePage/{}", item.id);
                self.jobs.run(move |_| match super::open(page.as_ref()) {
                    Ok(()) => Event::Done,
                    Err(error) => Event::Problem(format!("Could not open Steam: {error}")),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Code;

    #[test]
    fn codes_have_three_corners() {
        let code = Code::new("https://s.team/q/1/1234567890123456789").unwrap();
        assert_eq!(code.dark.len(), code.width * code.width);
        let dark = |x: usize, y: usize| code.dark[y * code.width + x];
        let last = code.width - 1;
        for (x, y) in [(0, 0), (last - 6, 0), (0, last - 6)] {
            // Dark, light and dark again from the outside.
            assert!((0..7).all(|i| dark(x + i, y) && dark(x, y + i)));
            assert!((1..6).all(|i| !dark(x + i, y + 1)));
            assert!(dark(x + 3, y + 3));
        }
    }
}
