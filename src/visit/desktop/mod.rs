//! Windows desktop companion for remote cat visits.

mod coat_editor;
mod network;
pub mod wire;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Pos2, Rect, Vec2};
use image::RgbaImage;
use serde_json::{Map, Value, json};

use self::coat_editor::CoatEditor;
use self::network::NetworkRunner;
use self::wire::{Prop, cat_message, decode_image, encode_jpeg, parse_cat, py_int, redact, same_bool};
use super::cat_image::{FoodBowl, PlayBall, cat_sprite, desktop_frame_x};
use super::crypto::{Invitation, parse_invitation};
use super::platform::{self, Screen};
use super::preview::{CatPositions, PreviewReceipt, VisitPreview};
use super::settings::Settings;
use crate::api::store::default_path;
use crate::fmt::round_int;
use crate::term::animation::{act, read_pane, state};
use crate::term::appearance::{Coat, load_coat};
use crate::term::care::{StatusLine, request};

pub const APP_ICON: &[u8] = include_bytes!("../../../assets/cat.ico");
pub const WORLD_WIDTH: f64 = 160.0;
pub const SPRITE_WIDTH: u32 = 96;
pub const SPRITE_HEIGHT: u32 = 64;
pub const MOVEMENT_SPEED: f64 = 0.875;
pub const DESKTOP_FPS: u32 = 30;
pub const PREVIEW_FPS: u32 = 15;
pub const MIN_CAT_PERCENT: u32 = 50;
pub const MAX_CAT_PERCENT: u32 = 500;

const MORE_ACTIONS: [(&str, &str); 7] = [
    ("叫貓", "call"),
    ("跳躍", "jump"),
    ("哄睡", "nap"),
    ("喚醒", "wake"),
    ("抬頭看你", "look"),
    ("洗臉", "paw"),
    ("打瞌睡", "doze"),
];

pub fn default_service() -> String {
    if let Some(address) = std::env::var("NEKO_VISIT_SERVICE").ok().filter(|a| !a.is_empty()) {
        return address;
    }
    if let Some(file) = std::env::current_exe()
        .ok()
        .and_then(|exe| std::fs::read_to_string(exe.with_file_name("visit-service.txt")).ok())
    {
        return file.trim().to_string();
    }
    // Release builds bake in the public service address.
    option_env!("NEKO_VISIT_SERVICE")
        .filter(|a| !a.is_empty())
        .unwrap_or("ws://127.0.0.1:8765/visit")
        .to_string()
}

fn pane_path() -> PathBuf {
    default_path().with_file_name("pane.json")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IRect {
    pub x: i64,
    pub y: i64,
    pub w: i64,
    pub h: i64,
}

impl IRect {
    pub fn bottom(&self) -> i64 {
        self.y + self.h - 1
    }
}

/// A click-through desktop layer with the local and visiting cats.
pub struct Overlay {
    pub width: i64,
    pub height: i64,
    pub cat_size_percent: u32,
    pub local: Option<RgbaImage>,
    pub local_x: f64,
    pub visitor: Option<RgbaImage>,
    pub visitor_x: f64,
    pub local_prop: Option<Prop>,
    pub visitor_prop: Option<Prop>,
    pub local_away: bool,
    pub sharing: bool,
    /// Bumped whenever a sprite changes, so textures upload only then.
    pub generation: u64,
}

impl Overlay {
    pub fn new(width: i64, height: i64) -> Overlay {
        Overlay {
            width,
            height,
            cat_size_percent: 100,
            local: None,
            local_x: 0.5,
            visitor: None,
            visitor_x: 0.5,
            local_prop: None,
            visitor_prop: None,
            local_away: false,
            sharing: false,
            generation: 0,
        }
    }

    pub fn sprite_rect(&self, x: f64) -> IRect {
        let width = round_int(SPRITE_WIDTH as f64 * self.cat_size_percent as f64 / 100.0) as i64;
        let height = round_int(SPRITE_HEIGHT as f64 * self.cat_size_percent as f64 / 100.0) as i64;
        IRect {
            x: round_int(x * self.width as f64) as i64 - width.div_euclid(2),
            y: self.height - height,
            w: width,
            h: height,
        }
    }

    pub fn prop_rect(&self, prop: &Prop) -> IRect {
        let image = prop.image();
        let scale = self.cat_size_percent as f64 / 100.0;
        let (w, h) = (round_int(image.width() as f64 * scale) as i64, round_int(image.height() as f64 * scale) as i64);
        IRect {
            x: prop.left(self.width as f64, scale),
            y: self.height - h - round_int(prop.lift() * scale) as i64,
            w,
            h,
        }
    }

    pub fn update_sprite(&mut self, image: RgbaImage, x: f64, prop: Option<Prop>, visitor: bool) {
        if visitor {
            self.visitor_prop = prop;
            self.visitor = Some(image);
            self.visitor_x = x;
        } else {
            self.local_prop = prop;
            self.local = Some(image);
            self.local_x = x;
        }
        self.generation += 1;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Home,
    Visit,
    Developer,
}

#[derive(Debug, Clone, PartialEq)]
enum Question {
    ConfirmJoin(u64),
    AcceptHost(u64),
    Rebirth,
    ShareApplications,
}

impl Question {
    fn text(&self) -> (&'static str, &'static str) {
        match self {
            Question::ConfirmJoin(_) => ("確認拜訪", "有人輸入邀請碼。確認這是你邀請的朋友嗎？"),
            Question::AcceptHost(_) => (
                "接受拜訪並顯示桌布",
                "接受後，對方的小視窗會看到你的桌布與貓咪。應用程式畫面只會在你另外開啟分享時顯示。確定接受嗎？",
            ),
            Question::Rebirth => ("讓貓咪重生", "要讓貓咪重新長大嗎？名字和紀錄會保留，體重與年齡會重新開始。"),
            Question::ShareApplications => ("開放應用程式畫面", "這次拜訪要讓對方看到貓咪附近的實際應用程式內容嗎？"),
        }
    }
}

struct Rendered {
    image: Option<RgbaImage>,
    x: f64,
    caption: String,
    nutrition: String,
    prop: Option<Prop>,
}

/// Everything the window and the overlay share.
pub struct Core {
    ctx: egui::Context,
    runtime: Arc<tokio::runtime::Runtime>,
    pub screen: Screen,
    pub overlay: Overlay,
    pub settings: Settings,
    pub idle_salt: u64,
    network: Option<NetworkRunner>,
    net_tx: mpsc::Sender<(u64, Value)>,
    net_rx: mpsc::Receiver<(u64, Value)>,
    next_runner: u64,
    pub invitation: Option<Invitation>,
    invite_deadline: Option<Instant>,
    pub role: Option<&'static str>,
    pub ready: bool,
    pub preview: VisitPreview,
    preview_receipt: PreviewReceipt,
    share_revision: i64,
    cat_pending: Option<Arc<std::sync::atomic::AtomicBool>>,
    preview_pending: Option<Arc<std::sync::atomic::AtomicBool>>,
    wallpaper: Option<RgbaImage>,
    wallpaper_override: Option<PathBuf>,
    local_image: Option<RgbaImage>,
    visitor_image: Option<RgbaImage>,
    pub positions: CatPositions,
    pub coat: Option<Coat>,
    nutrition: StatusLine,
    pub dead: bool,
    next_nutrition_check: Instant,
    pub cat_density: u32,
    pub developer_mode: bool,
    pub status: String,
    pub nutrition_label: String,
    pub activity_label: String,
    pub invite_link: String,
    pub copy_enabled: bool,
    pub diagnostic_log: VecDeque<String>,
    pub service_input: String,
    pub stun_input: String,
    preview_image: Option<RgbaImage>,
    preview_text: String,
    preview_generation: u64,
    question: Option<Question>,
    invite_prompt: Option<String>,
    pub tab: Tab,
    next_render: Instant,
    next_preview: Instant,
    next_expiry: Instant,
    invitations: Option<mpsc::Receiver<String>>,
    coat_editor: Option<CoatEditor>,
    textures: Textures,
    /// Starts the network for tests without a service.
    #[allow(clippy::type_complexity)]
    pub start_hook: Option<Box<dyn FnMut(&str, &Invitation, &str, Option<&str>) + Send>>,
}

#[derive(Default)]
struct Textures {
    local: Option<(u64, egui::TextureHandle)>,
    visitor: Option<(u64, egui::TextureHandle)>,
    props: Vec<(Prop, egui::TextureHandle)>,
    preview: Option<(u64, egui::TextureHandle)>,
}

fn texture(ctx: &egui::Context, slot: &mut Option<(u64, egui::TextureHandle)>, name: &str, generation: u64, image: &RgbaImage) -> egui::TextureId {
    let pixels = || egui::ColorImage::from_rgba_unmultiplied([image.width() as usize, image.height() as usize], image.as_raw());
    match slot {
        Some((g, handle)) if *g == generation => handle.id(),
        Some((g, handle)) => {
            handle.set(pixels(), egui::TextureOptions::NEAREST);
            *g = generation;
            handle.id()
        }
        None => {
            let handle = ctx.load_texture(name, pixels(), egui::TextureOptions::NEAREST);
            let id = handle.id();
            *slot = Some((generation, handle));
            id
        }
    }
}

impl Core {
    pub fn new(ctx: egui::Context, screen: Screen, settings: Settings) -> Core {
        let runtime = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("tokio runtime"),
        );
        let (net_tx, net_rx) = mpsc::channel();
        let mut settings = settings;
        let idle_salt = match settings.text("idle_salt").and_then(|s| s.trim().parse::<u64>().ok()) {
            Some(salt) => salt,
            None => {
                let salt: u64 = rand::random();
                settings.set("idle_salt", salt.to_string());
                salt
            }
        };
        let size = settings
            .get("desktop_cat_size")
            .and_then(|v| match v {
                Value::Number(n) => n.as_f64(),
                Value::String(s) => s.trim().parse::<f64>().ok(),
                _ => None,
            })
            .map(|v| v.trunc().clamp(MIN_CAT_PERCENT as f64, MAX_CAT_PERCENT as f64) as u32)
            .unwrap_or(100);
        let cat_density = match settings.text("desktop_cat_density") {
            // Preserve the old automatic choice once, before the user changes the size.
            None => {
                let d = if size > 200 { 2 } else { 1 };
                settings.set("desktop_cat_density", d);
                d
            }
            Some(d) => {
                if d == "2" {
                    2
                } else {
                    1
                }
            }
        };
        let developer_mode = settings.text("developer_mode").is_some_and(|v| v.to_lowercase() == "true");
        let service_input = settings.text("service_url").unwrap_or_else(default_service);
        let stun_input = settings
            .text("stun_url")
            .unwrap_or_else(|| std::env::var("NEKO_VISIT_STUN").unwrap_or_default());
        let mut overlay = Overlay::new(screen.width as i64, screen.height as i64);
        overlay.cat_size_percent = size;
        let now = Instant::now();
        Core {
            ctx,
            runtime,
            screen,
            overlay,
            settings,
            idle_salt,
            network: None,
            net_tx,
            net_rx,
            next_runner: 1,
            invitation: None,
            invite_deadline: None,
            role: None,
            ready: false,
            preview: VisitPreview::new(400, 240).unwrap(),
            preview_receipt: PreviewReceipt::default(),
            share_revision: 0,
            cat_pending: None,
            preview_pending: None,
            wallpaper: None,
            wallpaper_override: None,
            local_image: None,
            visitor_image: None,
            positions: CatPositions::default(),
            coat: load_coat(),
            nutrition: StatusLine::new(),
            dead: false,
            next_nutrition_check: now,
            cat_density,
            developer_mode,
            status: "我的貓在桌面上。".into(),
            nutrition_label: String::new(),
            activity_label: String::new(),
            invite_link: String::new(),
            copy_enabled: false,
            diagnostic_log: VecDeque::new(),
            service_input,
            stun_input,
            preview_image: None,
            preview_text: "拜訪開始後，這裡會顯示貓咪周圍".into(),
            preview_generation: 0,
            question: None,
            invite_prompt: None,
            tab: Tab::Home,
            next_render: now,
            next_preview: now,
            next_expiry: now,
            invitations: None,
            coat_editor: None,
            textures: Textures::default(),
            start_hook: None,
        }
    }

    // ───────── messages and settings ─────────

    pub fn log(&mut self, message: &str) {
        if self.developer_mode {
            let line = format!("{}  {}", chrono::Local::now().format("%H:%M:%S"), redact(message));
            self.diagnostic_log.push_back(line);
            while self.diagnostic_log.len() > 200 {
                self.diagnostic_log.pop_front();
            }
        }
    }

    pub fn show_error(&mut self, message: &str, detail: &str) {
        self.status = message.to_string();
        self.log(format!("{message}  {detail}").trim_end());
    }

    pub fn set_cat_size(&mut self, percent: u32) {
        let percent = percent.clamp(MIN_CAT_PERCENT, MAX_CAT_PERCENT);
        self.overlay.cat_size_percent = percent;
        self.overlay.generation += 1;
        self.settings.set("desktop_cat_size", percent);
    }

    pub fn set_density(&mut self, density: u32) {
        self.cat_density = density;
        self.settings.set("desktop_cat_density", density);
    }

    pub fn set_developer_mode(&mut self, enabled: bool) {
        self.developer_mode = enabled;
        self.settings.set("developer_mode", enabled);
        if enabled {
            self.tab = Tab::Developer;
        } else {
            self.diagnostic_log.clear();
            if self.tab == Tab::Developer {
                self.tab = Tab::Home;
            }
        }
    }

    // ───────── visit controls ─────────

    pub fn visibility(&self) -> VisitControls {
        let idle = self.role.is_none();
        let hosting = self.role == Some("host") && self.ready;
        VisitControls {
            prompt: idle,
            invite: idle,
            join: idle,
            copy: !self.invite_link.is_empty() && self.copy_enabled && !self.ready,
            preview: self.role == Some("owner") && self.ready,
            wallpaper: hosting,
            share: hosting,
            end: !idle,
        }
    }

    fn copy_invitation(&mut self) {
        let link = self.invite_link.clone();
        self.ctx.output_mut(|o| o.copied_text = link);
        self.status = "邀請已複製，請貼到聊天訊息傳給朋友。邀請在 10 分鐘內有效。".into();
    }

    fn wallpaper_path(&self) -> Option<PathBuf> {
        if let Some(p) = self.wallpaper_override.as_ref().filter(|p| p.is_file()) {
            return Some(p.clone());
        }
        platform::discover_wallpaper()
    }

    fn load_wallpaper(&mut self) -> bool {
        let Some(path) = self.wallpaper_path() else {
            return self.choose_wallpaper();
        };
        match image::open(&path) {
            Ok(source) => {
                let rgb = source.to_rgb8();
                let resized = image::imageops::resize(&rgb, self.screen.width, self.screen.height, image::imageops::FilterType::Lanczos3);
                self.wallpaper = Some(image::DynamicImage::ImageRgb8(resized).to_rgba8());
                true
            }
            Err(e) => {
                self.show_error("無法讀取桌布，請選擇其他圖片。", &e.to_string());
                self.choose_wallpaper()
            }
        }
    }

    fn choose_wallpaper(&mut self) -> bool {
        #[cfg(windows)]
        let chosen = rfd::FileDialog::new()
            .set_title("選擇接待者桌布")
            .add_filter("圖片", &["png", "jpg", "jpeg", "webp"])
            .pick_file();
        #[cfg(not(windows))]
        let chosen: Option<PathBuf> = None;
        let Some(chosen) = chosen else { return false };
        self.wallpaper_override = Some(chosen);
        self.load_wallpaper()
    }

    fn start_connection(&mut self, invitation: Invitation, role: &'static str, service_url: &str) {
        self.invite_deadline = (role == "owner").then(|| Instant::now() + Duration::from_secs(600));
        self.role = Some(role);
        self.ready = false;
        self.log(&format!("開始連線（{role}）"));
        let stun = Some(self.stun_input.trim().to_string()).filter(|s| !s.is_empty());
        if let Some(hook) = self.start_hook.as_mut() {
            hook(service_url, &invitation, role, stun.as_deref());
        } else {
            let id = self.next_runner;
            self.next_runner += 1;
            let ctx = self.ctx.clone();
            self.network = Some(NetworkRunner::start(
                id,
                &self.runtime,
                service_url.to_string(),
                invitation.clone(),
                role,
                stun,
                self.net_tx.clone(),
                move || ctx.request_repaint(),
            ));
        }
        self.invitation = Some(invitation);
        self.status = "正在連接拜訪服務...".into();
    }

    pub fn start_owner(&mut self) {
        let invitation = Invitation::create();
        let address = self.service_input.trim().to_string();
        match invitation.link(&address) {
            Ok(link) => self.invite_link = link,
            Err(e) => {
                self.show_error("目前無法建立邀請。你仍然可以接受朋友的邀請。", &e);
                return;
            }
        }
        if !self.developer_mode && address.starts_with("ws://") {
            self.show_error("目前尚未開放建立邀請。你仍然可以接受朋友的邀請。", "尚未設定公開拜訪服務");
            return;
        }
        self.start_connection(invitation, "owner", &address);
    }

    pub fn start_host(&mut self, text: &str) {
        let (service_url, invitation) = match parse_invitation(text, self.service_input.trim()) {
            Ok(v) => v,
            Err(e) => {
                self.show_error("無法讀取邀請，請重新貼上朋友傳來的完整連結。", &e);
                return;
            }
        };
        if !self.load_wallpaper() {
            self.status = "接待前請選擇桌布；不會以螢幕截圖取代桌布。".into();
            return;
        }
        self.service_input = service_url.clone();
        self.settings.set("service_url", service_url.clone());
        self.start_connection(invitation, "host", &service_url);
    }

    pub fn open_invitation(&mut self, text: &str) {
        self.ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Minimized(false));
        self.ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
        if text.is_empty() {
            return;
        }
        self.tab = Tab::Visit;
        if self.role.is_some() {
            self.status = "目前正在拜訪，請先結束這一場。".into();
            return;
        }
        self.start_host(text);
    }

    pub fn care(&mut self, operation: &str, animation: &str) {
        let result = match request(operation, &[]) {
            Ok(r) => r,
            Err(e) => {
                self.status = e;
                return;
            }
        };
        let cat = &result["cat"];
        let name = cat["name"].as_str().unwrap_or("").to_string();
        let dead = cat.get("dead").and_then(Value::as_bool).unwrap_or(false);
        let message = if dead {
            "貓咪已死亡。".to_string()
        } else {
            match act(animation, WORLD_WIDTH, 1.0, &name, &pane_path(), self.idle_salt, MOVEMENT_SPEED) {
                Ok(m) => m,
                Err(e) => {
                    self.show_error("無法更新貓咪狀態，請確認存檔後再試。", &e.to_string());
                    return;
                }
            }
        };
        if dead != self.dead {
            self.set_dead(dead);
            // Skip frames drawn before the operation.
            self.next_render = Instant::now();
            self.render_and_publish(true);
        }
        self.status = result
            .get("message")
            .and_then(Value::as_str)
            .filter(|m| !m.is_empty())
            .map(str::to_string)
            .unwrap_or(message);
    }

    fn set_dead(&mut self, dead: bool) {
        self.dead = dead;
        if dead {
            if self.role == Some("owner") {
                self.end_visit();
            }
            self.local_image = None;
            self.overlay.local = None;
            self.overlay.local_prop = None;
            self.overlay.generation += 1;
            self.activity_label.clear();
            self.status = "貓咪已死亡。按「讓貓咪重生」可讓牠回來。".into();
        } else {
            self.status = "貓咪重生了！".into();
        }
    }

    // ───────── the local cat ─────────

    fn render_local(&mut self, density: u32, refresh: bool) -> Rendered {
        if refresh || Instant::now() >= self.next_nutrition_check {
            if refresh {
                self.nutrition.invalidate();
            }
            self.nutrition.get(false);
            self.next_nutrition_check = Instant::now() + Duration::from_secs(1);
        }
        if self.nutrition.dead {
            return Rendered {
                image: None,
                x: 0.5,
                caption: String::new(),
                nutrition: self.nutrition.text.clone(),
                prop: None,
            };
        }
        let pane = read_pane(&pane_path(), WORLD_WIDTH);
        let now = crate::api::model::unix_now();
        let frame = state(pane.as_ref(), now, WORLD_WIDTH, self.idle_salt, MOVEMENT_SPEED);
        let mut prop = None;
        if let (Some(bowl), Some(pane)) = (frame.bowl, pane.as_ref()) {
            // Use the eating pose as the anchor on every surface, regardless of screen width.
            let meal = state(Some(pane), pane.start + pane.script.marks["eat0"], WORLD_WIDTH, 0, 1.0);
            let anchor = desktop_frame_x(meal.x, self.idle_salt, WORLD_WIDTH) / WORLD_WIDTH;
            prop = Some(Prop::Bowl(FoodBowl {
                x: anchor,
                offset: (bowl.0 - meal.x) * 2.0,
                level: bowl.1,
            }));
        } else if let (Some(ball), Some((anchor_x, offset))) = (frame.ball, frame.ball_anchor) {
            prop = Some(Prop::Ball(PlayBall {
                x: desktop_frame_x(anchor_x, self.idle_salt, WORLD_WIDTH) / WORLD_WIDTH,
                lift: ball.1 * 2.0,
                offset: offset * 2.0,
            }));
        }
        let x = desktop_frame_x(frame.x, self.idle_salt, WORLD_WIDTH) / WORLD_WIDTH;
        let image = cat_sprite(
            &frame,
            (SPRITE_WIDTH * density) as usize,
            (SPRITE_HEIGHT * density) as usize,
            2.0 * density as f64,
            self.coat.as_ref(),
        );
        Rendered {
            image: Some(image),
            x,
            caption: frame.caption,
            nutrition: self.nutrition.text.clone(),
            prop,
        }
    }

    fn render_and_publish(&mut self, refresh: bool) {
        let rendered = self.render_local(self.cat_density, refresh);
        self.local_image = rendered.image;
        self.positions.local = rendered.x;
        let dead = self.local_image.is_none();
        if dead != self.dead {
            self.set_dead(dead);
        }
        if let Some(image) = &self.local_image {
            let image = image.clone();
            if self.overlay.local_away {
                self.overlay.local = Some(image);
                self.overlay.local_x = self.positions.local;
                self.overlay.local_prop = rendered.prop;
            } else {
                self.overlay.update_sprite(image, self.positions.local, rendered.prop, false);
            }
        }
        let mut nutrition = rendered.nutrition;
        if !self.nutrition.error.is_empty() {
            if self.nutrition_label != "暫時無法讀取貓咪狀態" {
                let error = self.nutrition.error.clone();
                self.log(&error);
            }
            nutrition = "暫時無法讀取貓咪狀態".into();
        }
        self.nutrition_label = nutrition;
        self.activity_label = rendered.caption;
        let idle = self.cat_pending.as_ref().is_none_or(|p| !p.load(Ordering::SeqCst));
        if let (Some(image), true, Some("owner"), Some(network), true) = (&self.local_image, self.ready, self.role, &self.network, idle) {
            // Older hosts draw received sprites at their native dimensions.
            let wire = if image.dimensions() != (SPRITE_WIDTH, SPRITE_HEIGHT) {
                image::imageops::resize(image, SPRITE_WIDTH, SPRITE_HEIGHT, image::imageops::FilterType::Nearest)
            } else {
                image.clone()
            };
            self.cat_pending = Some(network.send(cat_message(&wire, self.positions.local, rendered.prop.as_ref())));
        }
    }

    fn send_preview(&mut self) {
        let (Some(network), true, Some("host"), Some(wallpaper), Some(visitor)) = (&self.network, self.ready, self.role, &self.wallpaper, &self.visitor_image)
        else {
            return;
        };
        if self.preview_pending.as_ref().is_some_and(|p| p.load(Ordering::SeqCst)) {
            return;
        }
        let visitor_rect = self.overlay.sprite_rect(self.positions.visitor);
        let mut sprites: Vec<(RgbaImage, i64, i64)> = Vec::new();
        let mut add = |image: &RgbaImage, rect: IRect| {
            let size = (rect.w.max(1) as u32, rect.h.max(1) as u32);
            let image = if image.dimensions() != size {
                image::imageops::resize(image, size.0, size.1, image::imageops::FilterType::Nearest)
            } else {
                image.clone()
            };
            sprites.push((image, rect.x, rect.y));
        };
        if !self.preview.applications_shared {
            if let Some(local) = &self.local_image {
                add(local, self.overlay.sprite_rect(self.positions.local));
            }
            add(visitor, visitor_rect);
            for prop in [self.overlay.local_prop, self.overlay.visitor_prop].into_iter().flatten() {
                add(&prop.image(), self.overlay.prop_rect(&prop));
            }
        }
        let refs: Vec<(&RgbaImage, i64, i64)> = sprites.iter().map(|(i, x, y)| (i, *x, *y)).collect();
        let screen = self.screen;
        let center = (visitor_rect.x + visitor_rect.w.div_euclid(2), visitor_rect.y + visitor_rect.h.div_euclid(2));
        let frame = self.preview.frame(wallpaper, center, &refs, |rect| platform::capture(rect, &screen));
        match frame {
            Ok(frame) => {
                let message = json!({
                    "type": "preview",
                    "image": encode_jpeg(&frame, 75),
                    "sharing": self.preview.applications_shared,
                    "revision": self.share_revision,
                });
                self.preview_pending = Some(network.send(message));
            }
            Err(e) => {
                if self.preview.applications_shared {
                    self.preview.stop_sharing();
                    self.share_revision += 1;
                    network.send(json!({"type": "share_state", "sharing": false, "revision": self.share_revision}));
                }
                self.overlay.sharing = false;
                self.overlay.generation += 1;
                self.show_error("畫面分享已停止。", &e);
            }
        }
    }

    pub fn toggle_sharing(&mut self, confirmed: bool) {
        if !(self.ready && self.role == Some("host")) {
            return;
        }
        if self.preview.applications_shared {
            self.preview.stop_sharing();
            self.status = "只分享桌布與貓咪。".into();
        } else {
            if !confirmed {
                self.question = Some(Question::ShareApplications);
                return;
            }
            self.preview.share_applications();
            self.status = "正在分享應用程式畫面；按上方按鈕可立即停止。".into();
        }
        self.overlay.sharing = self.preview.applications_shared;
        self.overlay.generation += 1;
        self.preview_pending = None;
        self.share_revision += 1;
        if let Some(network) = &self.network {
            network.send(json!({"type": "share_state", "sharing": self.preview.applications_shared, "revision": self.share_revision}));
        }
        self.send_preview();
    }

    // ───────── network events ─────────

    fn ask(&mut self, question: Question) {
        self.question = Some(question);
        // Bring the window forward so the question is seen even while minimized.
        self.ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Minimized(false));
        self.ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
        self.ctx.request_repaint_of(egui::ViewportId::ROOT);
    }

    pub fn on_event(&mut self, event: &Value) {
        let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
        if matches!(kind, "created" | "pending" | "waiting" | "join_request" | "active" | "ready") {
            self.log(&format!("拜訪事件：{kind}"));
        }
        let runner = self.network.as_ref().map_or(0, |n| n.id);
        match kind {
            "created" => {
                self.copy_enabled = true;
                self.copy_invitation();
            }
            "join_request" if self.role == Some("owner") => self.ask(Question::ConfirmJoin(runner)),
            "pending" if self.role == Some("host") => self.ask(Question::AcceptHost(runner)),
            "active" => {
                self.invite_deadline = None;
                self.overlay.local_away = self.role == Some("owner");
                self.overlay.generation += 1;
                self.status = "雙方已確認，貓咪準備出發了。".into();
            }
            "ready" => {
                self.ready = true;
                self.status = "貓咪正在拜訪。".into();
            }
            "message" => {
                let data = event.get("data").and_then(Value::as_object).cloned().unwrap_or_default();
                self.on_message(&data);
            }
            "transport" => {
                let mode = if event.get("mode").and_then(Value::as_str) == Some("direct") {
                    "直接連線"
                } else {
                    "加密中繼"
                };
                let reason = event.get("reason").and_then(Value::as_str).unwrap_or("");
                self.log(format!("傳輸方式：{mode} {reason}").trim_end());
            }
            "error" => {
                if !self.ready {
                    self.end_visit();
                }
                let detail = match event.get("message") {
                    Some(Value::String(s)) => s.clone(),
                    Some(other) => other.to_string(),
                    None => String::new(),
                };
                if matches!(detail.as_str(), "邀請不存在" | "邀請已過期" | "邀請已使用" | "邀請已存在") {
                    self.show_error(&detail, "");
                } else {
                    self.show_error("無法連上拜訪服務，請稍後再試。", &detail);
                }
            }
            "ended" => {
                let reason = event.get("reason").and_then(Value::as_str).unwrap_or("").to_string();
                self.log(&format!("拜訪結束：{reason}"));
                self.reset_visit();
            }
            _ => {}
        }
    }

    fn on_message(&mut self, message: &Map<String, Value>) {
        let kind = message.get("type").and_then(Value::as_str);
        let result: Result<(), String> = (|| {
            match (kind, self.role) {
                (Some("cat"), Some("host")) => {
                    let (image, x, prop) = parse_cat(message)?;
                    self.visitor_image = Some(image.clone());
                    self.positions.visitor = x;
                    self.overlay.update_sprite(image, x, prop, true);
                }
                (Some("share_state"), Some("owner")) => {
                    let revision = py_int(message.get("revision"))?;
                    let Some(Value::Bool(sharing)) = message.get("sharing") else {
                        return Err("分享狀態不正確".into());
                    };
                    self.preview_receipt.change_mode(revision, *sharing);
                    if !self.preview_receipt.sharing {
                        self.preview_image = None;
                        self.preview_text = "接待者已停止分享應用程式畫面，等待桌布畫面...".into();
                    }
                }
                (Some("preview"), Some("owner")) => {
                    let revision = py_int(message.get("revision"))?;
                    let sharing = message.get("sharing").ok_or("缺少分享狀態")?;
                    if !(revision == self.preview_receipt.revision && same_bool(Some(sharing), self.preview_receipt.sharing)) {
                        return Ok(());
                    }
                    self.preview_image = Some(decode_image(message.get("image").ok_or("缺少畫面")?, 800, 480)?);
                    self.preview_generation += 1;
                }
                _ => {}
            }
            Ok(())
        })();
        if let Err(e) = result {
            self.show_error("暫時無法顯示對方的畫面。", &e);
        }
    }

    fn reset_visit(&mut self) {
        self.network = None;
        self.preview.end_visit();
        self.cat_pending = None;
        self.preview_pending = None;
        self.share_revision = 0;
        self.preview_receipt = PreviewReceipt::default();
        self.overlay.sharing = false;
        self.overlay.local_away = false;
        self.overlay.local_x = self.positions.local;
        self.overlay.visitor = None;
        self.overlay.visitor_prop = None;
        self.overlay.generation += 1;
        self.visitor_image = None;
        self.invitation = None;
        self.invite_deadline = None;
        self.role = None;
        self.ready = false;
        self.invite_link.clear();
        self.copy_enabled = false;
        self.preview_image = None;
        self.preview_text = "拜訪開始後，這裡會顯示貓咪周圍".into();
        if matches!(
            self.question,
            Some(Question::ConfirmJoin(_) | Question::AcceptHost(_) | Question::ShareApplications)
        ) {
            self.question = None;
        }
        self.status = if self.dead {
            "拜訪已結束。".into()
        } else {
            "拜訪已結束，貓咪回家了。".into()
        };
    }

    pub fn end_visit(&mut self) {
        self.log("結束這次拜訪");
        if let Some(network) = &self.network {
            network.stop();
        }
        self.reset_visit();
    }

    fn answer(&mut self, question: Question, yes: bool) {
        match question {
            Question::ConfirmJoin(id) | Question::AcceptHost(id) => match &self.network {
                Some(n) if yes && n.id == id => n.confirm(),
                _ => self.end_visit(),
            },
            Question::Rebirth => {
                if yes {
                    self.care("rebirth", "jump");
                }
            }
            Question::ShareApplications => {
                if yes {
                    self.toggle_sharing(true);
                }
            }
        }
    }

    /// Timers and incoming events; runs from whichever window repaints.
    pub fn tick(&mut self) {
        while let Ok((id, event)) = self.net_rx.try_recv() {
            if self.network.as_ref().is_some_and(|n| n.id == id) {
                self.on_event(&event);
            }
        }
        let invitations: Vec<String> = self.invitations.as_ref().map(|rx| rx.try_iter().collect()).unwrap_or_default();
        for text in invitations {
            self.open_invitation(&text);
        }
        let now = Instant::now();
        if now >= self.next_render {
            self.next_render = now + Duration::from_secs_f64(1.0 / DESKTOP_FPS as f64);
            self.render_and_publish(false);
        }
        if now >= self.next_preview {
            self.next_preview = now + Duration::from_secs_f64(1.0 / PREVIEW_FPS as f64);
            self.send_preview();
        }
        if now >= self.next_expiry {
            self.next_expiry = now + Duration::from_secs(1);
            if self.invite_deadline.is_some_and(|d| now >= d) {
                self.end_visit();
                self.status = "邀請已過期，請重新產生。".into();
            }
        }
    }

    fn shutdown(&mut self) {
        if let Some(network) = &self.network {
            network.stop();
        }
    }
}

pub struct VisitControls {
    pub prompt: bool,
    pub invite: bool,
    pub join: bool,
    pub copy: bool,
    pub preview: bool,
    pub wallpaper: bool,
    pub share: bool,
    pub end: bool,
}

// ───────── windows ─────────

fn paint_overlay(ctx: &egui::Context, core: &mut Core) {
    let painter = ctx.layer_painter(egui::LayerId::background());
    let to_rect = |r: IRect| Rect::from_min_size(Pos2::new(r.x as f32, r.y as f32), Vec2::new(r.w as f32, r.h as f32));
    let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    let generation = core.overlay.generation;
    let o = &core.overlay;
    if let Some(local) = o.local.as_ref().filter(|_| !o.local_away) {
        let id = texture(ctx, &mut core.textures.local, "local-cat", generation, local);
        painter.image(id, to_rect(o.sprite_rect(o.local_x)), uv, Color32::WHITE);
    }
    if let Some(visitor) = &o.visitor {
        let id = texture(ctx, &mut core.textures.visitor, "visitor-cat", generation, visitor);
        painter.image(id, to_rect(o.sprite_rect(o.visitor_x)), uv, Color32::WHITE);
    }
    let props: Vec<Prop> = [if o.local_away { None } else { o.local_prop }, o.visitor_prop].into_iter().flatten().collect();
    for prop in props {
        let id = match core.textures.props.iter().find(|(p, _)| p.image() == prop.image()) {
            Some((_, handle)) => handle.id(),
            None => {
                let image = prop.image();
                let pixels = egui::ColorImage::from_rgba_unmultiplied([image.width() as usize, image.height() as usize], image.as_raw());
                let handle = ctx.load_texture("prop", pixels, egui::TextureOptions::NEAREST);
                let id = handle.id();
                core.textures.props.push((prop, handle));
                if core.textures.props.len() > 16 {
                    drop(core.textures.props.remove(0));
                }
                id
            }
        };
        painter.image(id, to_rect(core.overlay.prop_rect(&prop)), uv, Color32::WHITE);
    }
    if core.overlay.sharing {
        painter.rect_filled(
            Rect::from_min_size(Pos2::new(8.0, 8.0), Vec2::new(272.0, 34.0)),
            0.0,
            Color32::from_rgba_unmultiplied(155, 24, 24, 230),
        );
        painter.text(
            Pos2::new(16.0, 25.0),
            egui::Align2::LEFT_CENTER,
            "正在分享應用程式畫面",
            egui::FontId::proportional(15.0),
            Color32::WHITE,
        );
    }
}

fn install_fonts(ctx: &egui::Context) {
    let candidates = [
        r"C:\Windows\Fonts\msjh.ttc",
        r"C:\Windows\Fonts\msjhl.ttc",
        r"C:\Windows\Fonts\mingliub.ttc",
        r"C:\Windows\Fonts\msyh.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/System/Library/Fonts/PingFang.ttc",
    ];
    let Some(bytes) = candidates.iter().find_map(|p| std::fs::read(p).ok()) else {
        return;
    };
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert("cjk".into(), egui::FontData::from_owned(bytes));
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts.families.entry(family).or_default().push("cjk".into());
    }
    ctx.set_fonts(fonts);
}

pub struct App {
    core: Arc<Mutex<Core>>,
    overlay_id: egui::ViewportId,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, screen: Screen, incoming: String, invitations: mpsc::Receiver<String>, protocol_error: Option<String>) -> App {
        install_fonts(&cc.egui_ctx);
        let mut core = Core::new(cc.egui_ctx.clone(), screen, Settings::open(Settings::default_path()));
        core.invitations = Some(invitations);
        if let Some(e) = protocol_error {
            core.show_error("請在拜訪分頁貼上邀請連結。", &e);
        }
        if !incoming.is_empty() {
            core.open_invitation(&incoming);
        }
        App {
            core: Arc::new(Mutex::new(core)),
            overlay_id: egui::ViewportId::from_hash_of("temineko-overlay"),
        }
    }

    fn show_overlay(&self, ctx: &egui::Context, screen: Screen) {
        let core = self.core.clone();
        let builder = egui::ViewportBuilder::default()
            .with_title("TermiNeko 桌面貓")
            .with_position([screen.x as f32 / screen.scale as f32, screen.y as f32 / screen.scale as f32])
            .with_inner_size([screen.width as f32, screen.height as f32])
            .with_decorations(false)
            .with_transparent(true)
            .with_mouse_passthrough(true)
            .with_window_level(egui::WindowLevel::AlwaysOnTop)
            .with_taskbar(false)
            .with_resizable(false)
            .with_active(false);
        ctx.show_viewport_deferred(self.overlay_id, builder, move |ctx, _class| {
            let mut core = core.lock().unwrap();
            core.tick();
            egui::CentralPanel::default().frame(egui::Frame::none()).show(ctx, |_ui| {});
            paint_overlay(ctx, &mut core);
            ctx.request_repaint_after(Duration::from_millis(1000 / DESKTOP_FPS as u64));
        });
    }
}

impl eframe::App for App {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let screen = self.core.lock().unwrap().screen;
        self.show_overlay(ctx, screen);
        let mut core = self.core.lock().unwrap();
        core.tick();
        ui(ctx, &mut core);
        ctx.request_repaint_after(Duration::from_millis(1000 / DESKTOP_FPS as u64));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.core.lock().unwrap().shutdown();
    }
}

fn wide_button(ui: &mut egui::Ui, text: &str, enabled: bool) -> bool {
    ui.add_enabled(enabled, egui::Button::new(text).min_size(Vec2::new(ui.available_width(), 30.0)))
        .clicked()
}

fn ui(ctx: &egui::Context, core: &mut Core) {
    egui::TopBottomPanel::top("menu").show(ctx, |ui| {
        egui::menu::bar(ui, |ui| {
            ui.menu_button("設定", |ui| {
                ui.menu_button("桌面貓咪大小", |ui| {
                    let mut size = core.overlay.cat_size_percent;
                    ui.horizontal(|ui| {
                        let slider = egui::Slider::new(&mut size, MIN_CAT_PERCENT..=MAX_CAT_PERCENT).show_value(false);
                        ui.add_sized([200.0, 20.0], slider);
                        ui.label(format!("{size}%"));
                    });
                    if size != core.overlay.cat_size_percent {
                        core.set_cat_size(size);
                    }
                });
                ui.menu_button("貓咪繪製解析度", |ui| {
                    for density in [1, 2] {
                        let label = format!("{} × {}", SPRITE_WIDTH * density, SPRITE_HEIGHT * density);
                        if ui.radio(core.cat_density == density, label).clicked() {
                            core.set_density(density);
                            ui.close_menu();
                        }
                    }
                });
                if ui.button("讓貓咪重生…").clicked() {
                    core.question = Some(Question::Rebirth);
                    ui.close_menu();
                }
                ui.separator();
                let mut developer = core.developer_mode;
                if ui.checkbox(&mut developer, "開發者模式").clicked() {
                    core.set_developer_mode(developer);
                    ui.close_menu();
                }
            });
        });
        ui.horizontal(|ui| {
            ui.selectable_value(&mut core.tab, Tab::Home, "我的貓");
            ui.selectable_value(&mut core.tab, Tab::Visit, "拜訪");
            if core.developer_mode {
                ui.selectable_value(&mut core.tab, Tab::Developer, "開發者");
            }
        });
    });
    egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
        ui.add(egui::Label::new(core.status.as_str()).wrap());
        ui.horizontal(|ui| {
            ui.label(core.nutrition_label.as_str());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(core.activity_label.as_str());
            });
        });
    });
    egui::CentralPanel::default().show(ctx, |ui| {
        ui.add_space(12.0);
        match core.tab {
            Tab::Home => home(ui, core),
            Tab::Visit => visit(ctx, ui, core),
            Tab::Developer => developer(ui, core),
        }
    });
    dialogs(ctx, core);
}

fn home(ui: &mut egui::Ui, core: &mut Core) {
    let alive = !core.dead;
    ui.spacing_mut().item_spacing.y = 12.0;
    if wide_button(ui, "餵我的貓", alive) {
        core.care("feed", "eat");
    }
    if wide_button(ui, "摸我的貓", alive) {
        core.care("pet", "pet");
    }
    if wide_button(ui, "陪貓玩球", alive) {
        core.care("play", "play");
    }
    ui.add_enabled_ui(alive, |ui| {
        ui.menu_button("更多動作", |ui| {
            for (label, animation) in MORE_ACTIONS {
                if ui.button(label).clicked() {
                    core.care("status", animation);
                    ui.close_menu();
                }
            }
        });
    });
    if core.dead && wide_button(ui, "讓貓咪重生", true) {
        core.care("rebirth", "jump");
    }
    if wide_button(ui, "自訂外觀", true) {
        core.coat_editor = Some(CoatEditor::new(core.coat));
    }
}

fn visit(ctx: &egui::Context, ui: &mut egui::Ui, core: &mut Core) {
    ui.spacing_mut().item_spacing.y = 12.0;
    let v = core.visibility();
    if v.prompt {
        ui.add(egui::Label::new("想讓你的貓去朋友家，還是接朋友的貓來玩？").wrap());
    }
    if v.invite && wide_button(ui, "邀請朋友", !core.dead) {
        core.start_owner();
    }
    if v.join && wide_button(ui, "接受朋友的邀請", true) {
        core.invite_prompt = Some(String::new());
    }
    if v.copy && wide_button(ui, "再複製一次邀請", core.copy_enabled) {
        core.copy_invitation();
    }
    if v.preview {
        ui.vertical_centered(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(400.0, 240.0), egui::Sense::hover());
            ui.painter().rect_filled(rect, 0.0, Color32::from_rgb(0x24, 0x24, 0x24));
            if let Some(image) = core.preview_image.clone() {
                let generation = core.preview_generation;
                let id = texture(ctx, &mut core.textures.preview, "preview", generation, &image);
                let scale = (400.0 / image.width() as f32).min(240.0 / image.height() as f32);
                let size = Vec2::new(image.width() as f32 * scale, image.height() as f32 * scale);
                let target = Rect::from_center_size(rect.center(), size);
                ui.painter()
                    .image(id, target, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
            } else {
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    &core.preview_text,
                    egui::FontId::proportional(14.0),
                    Color32::from_gray(0xEE),
                );
            }
        });
    }
    if v.wallpaper && wide_button(ui, "選擇桌布", true) {
        core.choose_wallpaper();
    }
    if v.share {
        let label = if core.preview.applications_shared {
            "停止分享應用程式畫面"
        } else {
            "開放應用程式畫面"
        };
        if wide_button(ui, label, true) {
            core.toggle_sharing(false);
        }
    }
    if v.end && wide_button(ui, if core.ready { "結束拜訪" } else { "取消" }, true) {
        core.end_visit();
    }
}

fn developer(ui: &mut egui::Ui, core: &mut Core) {
    egui::Grid::new("developer").num_columns(2).show(ui, |ui| {
        ui.label("連線服務");
        if ui
            .add(egui::TextEdit::singleline(&mut core.service_input).desired_width(f32::INFINITY))
            .lost_focus()
        {
            let value = core.service_input.trim().to_string();
            core.settings.set("service_url", value);
        }
        ui.end_row();
        ui.label("STUN（可選）");
        if ui
            .add(egui::TextEdit::singleline(&mut core.stun_input).desired_width(f32::INFINITY))
            .lost_focus()
        {
            let value = core.stun_input.trim().to_string();
            core.settings.set("stun_url", value);
        }
        ui.end_row();
    });
    ui.label("診斷紀錄");
    let mut text = core.diagnostic_log.iter().cloned().collect::<Vec<_>>().join("\n");
    egui::ScrollArea::vertical().stick_to_bottom(true).show(ui, |ui| {
        ui.add(
            egui::TextEdit::multiline(&mut text)
                .interactive(true)
                .desired_width(f32::INFINITY)
                .desired_rows(12)
                .hint_text("開始拜訪後，連線事件會顯示在這裡。"),
        );
    });
}

fn dialogs(ctx: &egui::Context, core: &mut Core) {
    if let Some(question) = core.question.clone() {
        let (title, text) = question.text();
        let mut answer = None;
        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.add(egui::Label::new(text).wrap());
                ui.horizontal(|ui| {
                    if ui.button("是").clicked() {
                        answer = Some(true);
                    }
                    if ui.button("否").clicked() {
                        answer = Some(false);
                    }
                });
            });
        if let Some(yes) = answer {
            core.question = None;
            core.answer(question, yes);
        }
    }
    if let Some(mut text) = core.invite_prompt.take() {
        let mut done = None;
        egui::Window::new("接受朋友的邀請")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label("貼上朋友傳給你的邀請連結");
                let response = ui.add(egui::TextEdit::singleline(&mut text).desired_width(360.0));
                let entered = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.horizontal(|ui| {
                    if ui.button("確定").clicked() || entered {
                        done = Some(true);
                    }
                    if ui.button("取消").clicked() {
                        done = Some(false);
                    }
                });
            });
        match done {
            Some(true) if !text.trim().is_empty() => core.start_host(&text),
            Some(_) => {}
            None => core.invite_prompt = Some(text),
        }
    }
    if let Some(editor) = core.coat_editor.as_mut() {
        match editor.show(ctx) {
            Some(Some(coat)) => {
                core.coat = Some(coat);
                core.coat_editor = None;
            }
            Some(None) => core.coat_editor = None,
            None => {}
        }
    }
}

// ───────── entry point ─────────

fn check_install() -> Result<(), String> {
    image::load_from_memory(APP_ICON).map_err(|e| format!("無法載入桌面圖示：{e}"))?;
    let sprite = cat_sprite(&state(None, 0.0, WORLD_WIDTH, 0, 1.0), 96, 64, 2.0, None);
    if !sprite.pixels().any(|p| p[3] != 0) {
        return Err("Desktop renderer produced an empty sprite".into());
    }
    println!("TemiNeko Visit desktop dependencies are available.");
    Ok(())
}

fn icon() -> Option<egui::IconData> {
    let image = image::load_from_memory(APP_ICON).ok()?.to_rgba8();
    Some(egui::IconData {
        width: image.width(),
        height: image.height(),
        rgba: image.into_raw(),
    })
}

fn run(args: &[String]) -> Result<i32, String> {
    if args == ["--check-install"] {
        check_install()?;
        return Ok(0);
    }
    if let Some(error) = platform::desktop_error() {
        eprintln!("{error}");
        return Ok(2);
    }
    if args.len() > 1 {
        eprintln!("用法：neko-visit [邀請連結]");
        return Ok(2);
    }
    let incoming = args.first().cloned().unwrap_or_default();
    let server_name = super::ipc::server_name(&default_path());
    if super::ipc::send_to_running(&server_name, &incoming) {
        return Ok(0);
    }
    let lock_path = default_path().with_file_name("visit-app.lock");
    if let Some(parent) = lock_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let Some(_lock) = crate::api::file_lock::FileLock::try_exclusive(&lock_path).map_err(|e| e.to_string())? else {
        eprintln!("TemiNeko 桌面程式已經開啟，或無法取得程式鎖。");
        return Ok(2);
    };
    let screen = platform::primary_screen().ok_or("找不到桌面螢幕")?;
    let (tx, invitations) = mpsc::channel();
    let receiver_error = super::ipc::listen(&server_name, move |text| {
        let _ = tx.send(text);
    })
    .err();
    let protocol_error = match std::env::current_exe() {
        Ok(exe) => platform::register_windows_protocol(&exe).err().map(|e| e.to_string()),
        Err(e) => Some(e.to_string()),
    }
    .or(receiver_error);
    let mut viewport = egui::ViewportBuilder::default().with_title("TermiNeko").with_inner_size([540.0, 560.0]);
    if let Some(icon) = icon() {
        viewport = viewport.with_icon(Arc::new(icon));
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "TermiNeko",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, screen, incoming, invitations, protocol_error)))),
    )
    .map_err(|e| e.to_string())?;
    Ok(0)
}

pub fn main(args: &[String]) -> i32 {
    // A packaged app has no console; write startup failures where CI can read them.
    std::panic::set_hook(Box::new(|info| {
        let text = format!("{info}\n{}", std::backtrace::Backtrace::force_capture());
        if let Some(path) = std::env::var_os("TEMINEKO_STARTUP_ERROR_LOG") {
            let _ = std::fs::write(path, &text);
        }
        eprintln!("{text}");
    }));
    match run(args) {
        Ok(code) => code,
        Err(e) => {
            if let Some(path) = std::env::var_os("TEMINEKO_STARTUP_ERROR_LOG") {
                let _ = std::fs::write(path, format!("RuntimeError: {e}\n"));
            }
            eprintln!("neko-visit: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn core(dir: &std::path::Path) -> Core {
        let screen = Screen {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            scale: 1.0,
        };
        Core::new(egui::Context::default(), screen, Settings::open(dir.join("visit.json")))
    }

    type Starts = Arc<Mutex<Vec<(String, Invitation, String, Option<String>)>>>;

    fn record(core: &mut Core) -> Starts {
        let starts: Starts = Arc::default();
        let s = starts.clone();
        core.start_hook = Some(Box::new(move |url, inv, role, stun| {
            s.lock().unwrap().push((url.into(), inv.clone(), role.into(), stun.map(str::to_string)))
        }));
        starts
    }

    #[test]
    fn developer_mode_settings_and_private_log() {
        let dir = tempfile::tempdir().unwrap();
        Settings::open(dir.path().join("visit.json")).set("service_url", "wss://visit.example.org/visit");
        let mut c = core(dir.path());
        let starts = record(&mut c);
        let v = c.visibility();
        assert!(v.invite && !v.copy && !v.preview && !v.share);
        c.start_owner();
        assert_eq!(starts.lock().unwrap().last().unwrap().0, "wss://visit.example.org/visit");
        assert!(c.visibility().end && !c.visibility().invite);
        c.on_event(&json!({"type": "created"}));
        assert!(c.visibility().copy && c.diagnostic_log.is_empty());
        let (url, inv, _, _) = starts.lock().unwrap().last().unwrap().clone();
        assert_eq!(c.invite_link, inv.link(&url).unwrap());
        c.on_event(&json!({"type": "ready"}));
        assert!(c.visibility().preview && !c.visibility().share);
        c.end_visit();
        let link = Invitation::create().link("wss://friend.example.org/visit").unwrap();
        let wallpaper = dir.path().join("wall.png");
        RgbaImage::from_pixel(4, 4, image::Rgba([0, 0, 255, 255])).save(&wallpaper).unwrap();
        c.wallpaper_override = Some(wallpaper);
        c.start_host(&link);
        let last = starts.lock().unwrap().last().unwrap().clone();
        assert_eq!((last.0.as_str(), last.2.as_str()), ("wss://friend.example.org/visit", "host"));
        c.on_event(&json!({"type": "ready"}));
        assert!(c.visibility().share && !c.visibility().preview);
        assert!(!c.preview.applications_shared);
        c.end_visit();
        c.set_developer_mode(true);
        assert_eq!(c.tab, Tab::Developer);
        c.stun_input = "stun:test.example.org:3478".into();
        c.settings.set("stun_url", "stun:test.example.org:3478");
        c.on_event(&json!({"type": "transport", "mode": "relay"}));
        let log = || c.diagnostic_log.iter().cloned().collect::<Vec<_>>().join("\n");
        assert!(log().contains("中繼"));
        assert!(!c.status.contains("中繼"));
        let secret = Invitation::create().code().unwrap();
        c.on_event(&json!({"type": "error", "message": format!("handshake failed {secret}")}));
        let text = c.diagnostic_log.iter().cloned().collect::<Vec<_>>().join("\n");
        assert!(text.contains("handshake failed") && !text.contains(&secret));
        assert!(!c.status.contains("handshake"));

        let mut c = core(dir.path());
        let starts = record(&mut c);
        assert!(c.developer_mode && c.diagnostic_log.is_empty());
        assert_eq!(c.stun_input, "stun:test.example.org:3478");
        c.set_developer_mode(false);
        c.start_owner();
        assert_eq!(starts.lock().unwrap().last().unwrap().3.as_deref(), Some("stun:test.example.org:3478"));
    }

    #[test]
    fn plain_service_needs_developer_mode() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = core(dir.path());
        c.service_input = "ws://127.0.0.1:8765/visit".into();
        let starts = record(&mut c);
        c.start_owner();
        assert!(starts.lock().unwrap().is_empty());
        assert!(c.status.contains("尚未開放"));
        c.developer_mode = true;
        c.start_owner();
        assert_eq!(starts.lock().unwrap().len(), 1);
    }

    #[test]
    fn desktop_size_and_resolution_are_independent() {
        let dir = tempfile::tempdir().unwrap();
        Settings::open(dir.path().join("visit.json")).set("desktop_cat_size", 300);
        let mut c = core(dir.path());
        assert_eq!(c.overlay.cat_size_percent, 300);
        assert_eq!(c.cat_density, 2);
        c.set_density(1);
        assert_eq!(c.overlay.cat_size_percent, 300);
        for (value, percent) in [(1, 50), (200, 200), (201, 201), (999, 500), (200, 200)] {
            c.set_cat_size(value);
            let rect = c.overlay.sprite_rect(0.5);
            assert_eq!(
                (rect.w, rect.h),
                (round_int(96.0 * percent as f64 / 100.0) as i64, round_int(64.0 * percent as f64 / 100.0) as i64)
            );
            assert_eq!(rect.bottom(), c.overlay.height - 1);
            assert_eq!(c.settings.text("desktop_cat_size"), Some(percent.to_string()));
        }
        c.set_cat_size(50);
        c.set_density(2);
        assert_eq!(c.overlay.cat_size_percent, 50);
        assert_eq!(c.settings.text("desktop_cat_density").as_deref(), Some("2"));
    }

    #[test]
    fn rejected_join_request_ends_the_visit() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = core(dir.path());
        c.developer_mode = true;
        c.service_input = "ws://127.0.0.1:8765/visit".into();
        record(&mut c);
        c.start_owner();
        c.on_event(&json!({"type": "join_request"}));
        assert!(matches!(c.question, Some(Question::ConfirmJoin(_))));
        let q = c.question.take().unwrap();
        c.answer(q, false);
        assert!(c.role.is_none() && c.visibility().invite);
        c.start_owner();
        assert_eq!(c.role, Some("owner"));
    }

    #[test]
    fn local_cat_renders_at_both_densities() {
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        unsafe { std::env::set_var("NEKO_STATE", dir.path().join("state.json")) };
        let mut c = core(dir.path());
        for (density, size) in [(1, (96, 64)), (2, (192, 128))] {
            let started = Instant::now();
            let r = c.render_local(density, true);
            assert_eq!(r.image.unwrap().dimensions(), size);
            assert!(started.elapsed() < Duration::from_secs(5));
        }
    }
}
