// SPDX-License-Identifier: GPL-3.0-or-later
// Nexus Crate applet - Copyright (C) 2026 Nexus Trading Systems

use std::path::Path;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use cosmic::app::{Core, Task};
use cosmic::applet::token::subscription::{TokenRequest, TokenUpdate, activation_token_subscription};
use cosmic::applet::{menu_button, padded_control};
use cosmic::cctk::sctk::reexports::calloop;
use cosmic::cosmic_config::{self, CosmicConfigEntry};
use cosmic::cosmic_theme::Spacing;
use cosmic::iced::platform_specific::shell::wayland::commands::popup::destroy_popup;
use cosmic::iced::widget::{Column, Row, column, row};
use cosmic::iced::{Alignment, Border, Color, Length, Rectangle, Subscription, window};
use cosmic::widget::dropdown::popup_dropdown;
use cosmic::widget::rectangle_tracker::{RectangleTracker, RectangleUpdate, rectangle_tracker_subscription};
use cosmic::widget::{Id, autosize, button, container, divider, icon, scrollable, text, toggler};
use cosmic::{Element, surface, theme};

use crate::saver::Saver;
use crate::config::{AppletConfig, ICON_MODE_LABELS, IconMode, REFRESH_CHOICES_MS, REFRESH_LABELS, SIZE_LABELS, SIZE_PX};
use crate::sensors::{self, Hardware, NvidiaStats, Readings, Sampler, Want};

const APP_ID: &str = "io.github.sibunzana_ctrl.NexusCrate.Applet";
const NEXUS_CRATE: &str = "/usr/local/bin/nexus-crate";
/// nvidia-smi is never run more often than this, whatever the refresh rate.
const NVIDIA_MIN_INTERVAL: Duration = Duration::from_secs(3);
/// Tallest a popup view gets before it scrolls: fits a 768-pixel-high screen
/// with the panel, the Sensors/Settings switch and "Open Nexus Crate".
const POPUP_SCROLL_MAX: f32 = 560.0;

static AUTOSIZE_ID: LazyLock<Id> = LazyLock::new(|| Id::new("nexus-autosize"));

const ICON_CPU: &[u8] = include_bytes!("../icons/cpu.svg");
const ICON_TEMP: &[u8] = include_bytes!("../icons/temperature.svg");
const ICON_RAM: &[u8] = include_bytes!("../icons/memory.svg");
const ICON_FAN: &[u8] = include_bytes!("../icons/fan.svg");
const ICON_GPU: &[u8] = include_bytes!("../icons/gpu.svg");
// Bundled: the power-profile icons are only in Adwaita, which COSMIC doesn't fall back to.
const ICON_SILENT: &[u8] = include_bytes!("../icons/profile-silent.svg");
const ICON_BALANCED: &[u8] = include_bytes!("../icons/profile-balanced.svg");
const ICON_TURBO: &[u8] = include_bytes!("../icons/profile-turbo.svg");

fn profile_svg(p: &str) -> &'static [u8] {
    match p {
        "quiet" | "low-power" => ICON_SILENT,
        "performance" => ICON_TURBO,
        _ => ICON_BALANCED,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Cpu,
    Temp,
    Ram,
    Net,
    Disk,
    Fan,
    GpuFan,
    Profile,
    Gpu,
    Battery,
}

/// Icons drawn a little dimmer than the numbers, so the numbers lead.
const DIM: f32 = 0.7;

/// The applet text colour (the panel's on-background colour, what the clock
/// uses), dimmed like the icons. For text labels and "·" separators.
fn dim_style(t: &cosmic::Theme) -> cosmic::iced::widget::text::Style {
    let mut c: Color = t.cosmic().on_bg_color().into();
    c.a = DIM;
    let mut style = <cosmic::Theme as cosmic::iced::widget::text::Catalog>::style(t, &cosmic::theme::Text::Default);
    style.color = Some(c);
    style
}

enum PanelIcon {
    Svg(&'static [u8]),
    Named(String),
}

struct PanelItem {
    icon: Option<PanelIcon>,
    /// Shown instead of the icon when icons are hidden.
    label: Option<&'static str>,
    value: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Sensors,
    Settings,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Gpu {
    /// No NVIDIA GPU in this machine.
    Absent,
    /// runtime_status is not "active" (suspended, suspending, ...): never polled.
    Asleep(String),
    Awake,
}

#[derive(Clone, Debug)]
pub enum Message {
    Tick,
    Nvidia(Option<NvidiaStats>),
    TogglePopup,
    CloseRequested(window::Id),
    Rectangle(RectangleUpdate<u32>),
    Surface(surface::Action<Message>),
    Config(AppletConfig),
    Show(Item, bool),
    Refresh(usize),
    Size(usize),
    Icons(usize),
    Interface(usize),
    ShowTab(Tab),
    OpenNexusCrate,
    Token(TokenUpdate),
}

pub struct NexusApplet {
    core: Core,
    popup: Option<window::Id>,
    popup_open: bool,
    rectangle_tracker: Option<RectangleTracker<u32>>,
    rectangle: Rectangle,
    token_tx: Option<calloop::channel::Sender<TokenRequest>>,
    config: AppletConfig,
    config_handler: Option<cosmic_config::Config>,
    hw: Hardware,
    sampler: Sampler,
    readings: Readings,
    gpu: Gpu,
    nvidia: Option<NvidiaStats>,
    smi_busy: bool,
    smi_last: Option<Instant>,
    tab: Tab,
    saver: Saver,
    on_battery: bool,
    /// Dropdown labels and the interface each one selects ("" = all physical).
    iface_labels: Vec<String>,
    iface_values: Vec<String>,
}

impl NexusApplet {
    /// What to read on this refresh: the panel items, or everything while the
    /// popup is open.
    fn want(&self) -> Want {
        if self.popup_open {
            return Want::all();
        }
        let c = &self.config;
        Want {
            cpu: c.show_cpu,
            temp: c.show_temp,
            ram: c.show_ram,
            net: c.show_net,
            disk: c.show_disk,
            fans: c.show_fan || c.show_gpu_fan,
            profile: c.show_profile,
            battery: c.show_battery,
        }
    }

    /// Polling an awake GPU can keep it awake. Poll for the panel's GPU item
    /// (the user turned GPU stats on), or while the popup is open on the
    /// charger. Never otherwise on battery.
    fn nvidia_wanted(&self) -> bool {
        self.config.show_gpu || (self.popup_open && !self.on_battery)
    }

    /// The refresh interval: the one chosen in Settings, or at least 5 s while
    /// battery saver is active and its "applet refreshes every 5 seconds" option is on.
    fn refresh_ms(&self) -> u32 {
        let ms = self.config.refresh_ms();
        if self.saver.active && self.saver.applet_slow { ms.max(5000) } else { ms }
    }

    fn tick(&mut self) -> Task<Message> {
        self.on_battery = self.hw.on_battery();
        self.saver = Saver::read();
        let want = self.want();
        self.sampler.reset_unwanted(&want);
        self.readings = self.sampler.sample(&self.hw, &want, &self.config.net_iface);
        self.update_iface_choices();

        if !self.hw.has_nvidia() {
            self.gpu = Gpu::Absent;
            return Task::none();
        }
        // Reading runtime_status does not wake the GPU. Only an already-awake
        // GPU is queried, so the applet never powers it up.
        match self.hw.gpu_status() {
            Some(s) if s == "active" => self.gpu = Gpu::Awake,
            other => {
                self.gpu = Gpu::Asleep(other.unwrap_or_else(|| "unknown".into()));
                self.nvidia = None;
                return Task::none();
            }
        }
        let interval = Duration::from_millis(u64::from(self.refresh_ms())).max(NVIDIA_MIN_INTERVAL);
        // Ticks jitter by a few ms; don't let that push a poll to the next tick.
        let due = self.smi_last.is_none_or(|t| t.elapsed() + Duration::from_millis(150) >= interval);
        if self.nvidia_wanted() && self.hw.has_nvidia_smi && !self.smi_busy && due {
            self.smi_busy = true;
            self.smi_last = Some(Instant::now());
            return cosmic::task::future(async { Message::Nvidia(sensors::nvidia_smi().await) });
        }
        Task::none()
    }

    fn update_iface_choices(&mut self) {
        let mut labels = vec!["All physical".to_owned()];
        let mut values = vec![String::new()];
        for i in &self.sampler.interfaces {
            labels.push(if i.physical { i.name.clone() } else { format!("{} (virtual)", i.name) });
            values.push(i.name.clone());
        }
        let chosen = &self.config.net_iface;
        if !chosen.is_empty() && !values.contains(chosen) {
            labels.push(format!("{chosen} (not present)"));
            values.push(chosen.clone());
        }
        self.iface_labels = labels;
        self.iface_values = values;
    }

    fn save<T>(&mut self, set: impl FnOnce(&mut AppletConfig, &cosmic_config::Config, T) -> Result<bool, cosmic_config::Error>, value: T, plain: impl FnOnce(&mut AppletConfig, T)) {
        match self.config_handler.as_ref() {
            Some(h) => {
                if let Err(e) = set(&mut self.config, h, value) {
                    eprintln!("nexus-crate-applet: could not save setting: {e}");
                }
            }
            None => plain(&mut self.config, value),
        }
    }

    // ------------------------------------------------------------ panel ---

    /// Text size in px chosen in the popup, or None for Auto (follow the panel).
    fn text_px(&self) -> Option<u16> {
        self.config.size_px()
    }

    /// Icons at the size the stock applets use (16 px on an XS panel), or
    /// just above the chosen text size.
    fn panel_icon_size(&self) -> u16 {
        match self.text_px() {
            Some(px) => px + 2,
            None => self.core.applet.suggested_size(true).0,
        }
    }

    fn icon_el(&self, i: &PanelIcon) -> Element<'_, Message> {
        let size = self.panel_icon_size();
        match i {
            PanelIcon::Svg(bytes) => icon::from_svg_bytes(*bytes).symbolic(true).icon().size(size).opacity(DIM).into(),
            PanelIcon::Named(name) => icon::from_name(name.clone()).size(size).symbolic(true).icon().opacity(DIM).into(),
        }
    }

    /// Panel text exactly like the stock applets (the clock): the theme's
    /// interface font and colour. Numbers are padded with figure spaces, which
    /// are as wide as a digit, so the width stays steady without a mono font.
    fn panel_text(&self, s: String) -> cosmic::widget::Text<'_, cosmic::Theme> {
        let t = self.core.applet.text(s);
        match self.text_px() {
            Some(px) => t.size(px),
            None => t,
        }
    }

    fn dim_text(&self, s: String) -> Element<'_, Message> {
        self.panel_text(s).class(cosmic::theme::Text::Custom(dim_style)).into()
    }

    fn panel_items(&self) -> Vec<PanelItem> {
        let c = &self.config;
        let r = &self.readings;
        let mut items = Vec::new();
        let mut add = |icon: Option<PanelIcon>, label: Option<&'static str>, value: String| {
            items.push(PanelItem { icon, label, value });
        };
        if c.show_cpu {
            add(Some(PanelIcon::Svg(ICON_CPU)), Some("CPU"), pct(r.cpu_percent));
        }
        if c.show_temp && self.hw.has_cpu_temp() {
            add(Some(PanelIcon::Svg(ICON_TEMP)), Some("TEMP"), r.cpu_temp.map_or("--°".into(), |t| format!("{t:\u{2007}>2.0}°")));
        }
        if c.show_ram {
            add(Some(PanelIcon::Svg(ICON_RAM)), Some("RAM"), pct(r.ram.map(|(u, t)| u as f64 / t.max(1) as f64 * 100.0)));
        }
        if c.show_net {
            // The arrows already say what it is: no icon or label.
            add(None, None, r.net.map_or_else(|| sensors::placeholder_pair("↓", "↑"), |n| sensors::fmt_pair(n, "↓", "↑")));
        }
        if c.show_disk {
            add(
                Some(PanelIcon::Named("drive-harddisk-symbolic".into())),
                Some("DISK"),
                r.disk.map_or_else(|| sensors::placeholder_pair("R", "W"), |d| sensors::fmt_pair(d, "R", "W")),
            );
        }
        let rpm_text = |v: Option<u32>| v.map_or("--rpm".into(), |v| format!("{v:\u{2007}>4}rpm"));
        if c.show_fan && self.hw.cpu_fan().is_some() {
            let rpm = self.hw.cpu_fan().and_then(|i| r.fans.get(i)).and_then(|(_, v)| *v);
            add(Some(PanelIcon::Svg(ICON_FAN)), Some("FAN"), rpm_text(rpm));
        }
        if c.show_gpu_fan && self.hw.gpu_fan().is_some() {
            // The EC reports this fan, so the dGPU is never touched.
            let rpm = self.hw.gpu_fan().and_then(|i| r.fans.get(i)).and_then(|(_, v)| *v);
            add(Some(PanelIcon::Svg(ICON_GPU)), Some("GPU FAN"), rpm_text(rpm));
        }
        if c.show_profile {
            if let Some(p) = &r.profile {
                add(Some(PanelIcon::Svg(profile_svg(p))), None, sensors::profile_label(p));
            }
        }
        if c.show_gpu && self.hw.has_nvidia() {
            let t = match (&self.gpu, &self.nvidia) {
                (Gpu::Asleep(_), _) => "asleep".to_owned(),
                (_, Some(NvidiaStats { temp: Some(t), .. })) => format!("{t:\u{2007}>2}°"),
                _ => "--°".to_owned(),
            };
            add(Some(PanelIcon::Svg(ICON_GPU)), Some("GPU"), t);
        }
        if c.show_battery {
            if let Some(b) = &r.battery {
                add(Some(PanelIcon::Named(sensors::battery_icon(b))), Some("BAT"), format!("{:\u{2007}>3}%", b.percent));
            }
        }
        items
    }

    /// The panel row in the chosen icon style.
    fn panel_content(&self, horizontal: bool) -> Element<'_, Message> {
        let items = self.panel_items();
        let mode = self.config.icon_mode();
        // Between items: the gap between two stock applets (2 x applet padding,
        // 16 px on an XS panel). Inside an item: icon or label to its value.
        let gap = 2 * self.core.applet.suggested_padding(true).1;
        let inner = 4;
        if items.is_empty() {
            // Everything switched off: keep something to click.
            return self.icon_el(&PanelIcon::Svg(ICON_CPU));
        }
        let els: Vec<Element<'_, Message>> = match mode {
            IconMode::Off => {
                let mut v = Vec::new();
                for (i, it) in items.into_iter().enumerate() {
                    if i > 0 {
                        v.push(self.dim_text("·".into()));
                    }
                    v.push(self.panel_text(it.value).into());
                }
                v
            }
            IconMode::Show | IconMode::Labels => items
                .into_iter()
                .map(|it| {
                    let lead: Option<Element<'_, Message>> = match mode {
                        IconMode::Show => it.icon.as_ref().map(|i| self.icon_el(i)),
                        _ => it.label.map(|l| self.dim_text(l.to_owned())),
                    };
                    let mut r = Row::new().spacing(inner).align_y(Alignment::Center);
                    if let Some(l) = lead {
                        r = r.push(l);
                    }
                    r.push(self.panel_text(it.value)).into()
                })
                .collect(),
        };
        let spacing = if mode == IconMode::Off { 6 } else { gap };
        if horizontal {
            Row::with_children(els).spacing(spacing).align_y(Alignment::Center).into()
        } else {
            Column::with_children(els).spacing(6).align_x(Alignment::Center).into()
        }
    }

    // ------------------------------------------------------------ popup ---

    fn value_row<'a>(&self, label: impl Into<String>, value: impl Into<String>) -> Element<'a, Message> {
        padded_control(
            row![
                text::body(label.into()).width(Length::Fill),
                text::body(value.into()).font(cosmic::font::mono()),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        )
        .into()
    }

    fn heading<'a>(&self, label: &'a str) -> Element<'a, Message> {
        padded_control(text::heading(label)).into()
    }

    fn toggle<'a>(&self, label: &'a str, on: bool, item: Item) -> Element<'a, Message> {
        padded_control(
            toggler(on)
                .on_toggle(move |v| Message::Show(item, v))
                .label(label.to_owned())
                .text_size(14)
                .width(Length::Fill),
        )
        .into()
    }

    fn sensors_view(&self) -> Element<'_, Message> {
        let Spacing { space_xxs, space_s, .. } = theme::active().cosmic().spacing;
        let sep = || -> Element<'_, Message> {
            padded_control(divider::horizontal::default()).padding([space_xxs, space_s]).into()
        };
        let r = &self.readings;
        let mut c: Vec<Element<'_, Message>> = Vec::new();

        c.push(self.heading("System"));
        c.push(self.value_row("CPU usage", r.cpu_percent.map_or("…".into(), |p| format!("{p:.0}%"))));
        if self.hw.has_cpu_temp() {
            c.push(self.value_row("CPU temperature", r.cpu_temp.map_or("…".into(), |t| format!("{t:.0} °C"))));
        }
        if let Some((used, total)) = r.ram {
            c.push(self.value_row(
                "Memory",
                format!("{} / {} ({:.0}%)", sensors::fmt_bytes(used), sensors::fmt_bytes(total), used as f64 / total.max(1) as f64 * 100.0),
            ));
        }
        let iface = if self.config.net_iface.is_empty() { "all physical".to_owned() } else { self.config.net_iface.clone() };
        c.push(self.value_row(
            format!("Network ({iface})"),
            r.net.map_or("…".into(), |n| format!("↓ {}   ↑ {}", sensors::fmt_rate(n.down), sensors::fmt_rate(n.up))),
        ));
        c.push(self.value_row(
            "Disk",
            r.disk.map_or("…".into(), |d| format!("read {} · write {}", sensors::fmt_rate(d.down), sensors::fmt_rate(d.up))),
        ));

        if !self.hw.fans.is_empty() || r.profile.is_some() {
            c.push(sep());
            c.push(self.heading("Cooling"));
            for (label, rpm) in &r.fans {
                c.push(self.value_row(label.clone(), rpm.map_or("unavailable".into(), |v| format!("{v} RPM"))));
            }
            if let Some(p) = &r.profile {
                c.push(self.value_row("Fan profile", sensors::profile_label(p)));
            }
        }

        if self.hw.has_nvidia() {
            c.push(sep());
            c.push(self.heading("NVIDIA GPU"));
            match (&self.gpu, &self.nvidia) {
                (Gpu::Asleep(s), _) => c.push(self.value_row("Status", format!("Asleep ({s})"))),
                (_, _) if !self.hw.has_nvidia_smi => c.push(self.value_row("Status", "Awake (no nvidia-smi)")),
                (_, _) if !self.nvidia_wanted() => c.push(self.value_row("Status", "Awake, not polled on battery")),
                (_, None) => c.push(self.value_row("Status", "Awake, reading…")),
                (_, Some(n)) => {
                    c.push(self.value_row("Temperature", n.temp.map_or("n/a".into(), |t| format!("{t} °C"))));
                    c.push(self.value_row("Power", n.watts.map_or("n/a".into(), |w| format!("{w:.1} W"))));
                    c.push(self.value_row("Load", n.load.map_or("n/a".into(), |l| format!("{l}%"))));
                }
            }
            if let Gpu::Asleep(_) = self.gpu {
                c.push(padded_control(text::caption("Not polled while asleep, so it stays asleep.")).into());
            } else if !self.nvidia_wanted() {
                c.push(padded_control(text::caption("Turn on the GPU item in Settings to read it on battery.")).into());
            }
        }

        if let Some(b) = &r.battery {
            c.push(sep());
            c.push(self.heading("Battery"));
            c.push(self.value_row("Charge", format!("{}% · {}", b.percent, b.status)));
            c.push(self.value_row("Battery saver", self.saver.label()));
            c.push(self.value_row(
                "Charge limit",
                match b.limit {
                    Some(l) if l < 100 => format!("{l}%"),
                    Some(_) => "Off (100%)".into(),
                    None => "not supported".into(),
                },
            ));
        }
        Column::with_children(c).into()
    }

    fn dropdown_row<'a>(&self, label: &'a str, dropdown: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
        padded_control(row![text::body(label).width(Length::Fill), dropdown.into()].spacing(12).align_y(Alignment::Center)).into()
    }

    fn settings_view(&self) -> Element<'_, Message> {
        let Spacing { space_xxs, space_s, .. } = theme::active().cosmic().spacing;
        let k = &self.config;
        let parent = self.popup.unwrap_or(window::Id::NONE);
        let mut c: Vec<Element<'_, Message>> = Vec::new();

        // The choices first, then the item switches.
        c.push(self.dropdown_row(
            "Size",
            popup_dropdown(&SIZE_LABELS[..], Some(usize::from(k.size_index())), Message::Size, parent, Message::Surface, |m| m),
        ));
        c.push(self.dropdown_row(
            "Icons",
            popup_dropdown(&ICON_MODE_LABELS[..], Some(k.icon_mode() as usize), Message::Icons, parent, Message::Surface, |m| m),
        ));
        let refresh_idx = REFRESH_CHOICES_MS.iter().position(|&m| m == k.refresh_ms());
        c.push(self.dropdown_row(
            "Refresh every",
            popup_dropdown(&REFRESH_LABELS[..], refresh_idx, Message::Refresh, parent, Message::Surface, |m| m),
        ));
        let iface_idx = self.iface_values.iter().position(|v| *v == k.net_iface);
        c.push(self.dropdown_row(
            "Network interface",
            popup_dropdown(&self.iface_labels[..], iface_idx, Message::Interface, parent, Message::Surface, |m| m),
        ));
        c.push(padded_control(text::caption("NVIDIA is read at most every 3 s, and only while it is awake.")).into());

        c.push(padded_control(divider::horizontal::default()).padding([space_xxs, space_s]).into());
        c.push(self.heading("Show in panel"));
        c.push(self.toggle("CPU usage", k.show_cpu, Item::Cpu));
        if self.hw.has_cpu_temp() {
            c.push(self.toggle("CPU temperature", k.show_temp, Item::Temp));
        }
        c.push(self.toggle("Memory", k.show_ram, Item::Ram));
        c.push(self.toggle("Network", k.show_net, Item::Net));
        c.push(self.toggle("Disk read/write", k.show_disk, Item::Disk));
        if self.hw.cpu_fan().is_some() {
            c.push(self.toggle("CPU fan", k.show_fan, Item::Fan));
        }
        if self.hw.gpu_fan().is_some() {
            c.push(self.toggle("GPU fan", k.show_gpu_fan, Item::GpuFan));
        }
        c.push(self.toggle("Fan profile", k.show_profile, Item::Profile));
        if self.hw.has_nvidia() {
            c.push(self.toggle("GPU temperature", k.show_gpu, Item::Gpu));
        }
        if self.hw.has_battery() {
            c.push(self.toggle("Battery", k.show_battery, Item::Battery));
        }
        Column::with_children(c).into()
    }
}

fn pct(v: Option<f64>) -> String {
    v.map_or("--%".into(), |p| format!("{p:\u{2007}>2.0}%"))
}

impl cosmic::Application for NexusApplet {
    type Executor = cosmic::SingleThreadExecutor;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = APP_ID;

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(core: Core, _flags: ()) -> (Self, Task<Message>) {
        let config_handler = cosmic_config::Config::new(APP_ID, AppletConfig::VERSION).ok();
        let config = config_handler
            .as_ref()
            .map(|h| AppletConfig::get_entry(h).unwrap_or_else(|(_, c)| c))
            .unwrap_or_default();
        let mut app = Self {
            core,
            popup: None,
            popup_open: false,
            rectangle_tracker: None,
            rectangle: Rectangle::default(),
            token_tx: None,
            config,
            config_handler,
            hw: Hardware::detect(),
            sampler: Sampler::new(),
            readings: Readings::default(),
            gpu: Gpu::Absent,
            nvidia: None,
            smi_busy: false,
            smi_last: None,
            tab: Tab::Sensors,
            saver: Saver::default(),
            on_battery: false,
            iface_labels: Vec::new(),
            iface_values: Vec::new(),
        };
        let task = app.tick();
        (app, task)
    }

    fn on_close_requested(&self, id: window::Id) -> Option<Message> {
        Some(Message::CloseRequested(id))
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tick => return self.tick(),
            Message::Nvidia(stats) => {
                self.smi_busy = false;
                // The GPU may have gone to sleep while nvidia-smi ran.
                self.nvidia = if self.gpu == Gpu::Awake { stats } else { None };
            }
            Message::TogglePopup => {
                if let Some(p) = self.popup.take() {
                    self.popup_open = false;
                    return destroy_popup(p);
                }
                self.popup_open = true;
                self.tab = Tab::Sensors;
                // Fresh NVIDIA numbers, not ones left from minutes ago.
                self.nvidia = None;
                self.smi_last = None;
                let open = cosmic::surface::surface_task(cosmic::surface::action::app_popup(
                    |_| Default::default(),
                    |app: &mut Self| {
                        let new_id = window::Id::unique();
                        app.popup = Some(new_id);
                        let mut s = app.core.applet.get_popup_settings(
                            app.core.main_window_id().unwrap(),
                            new_id,
                            None,
                            None,
                            None,
                        );
                        let Rectangle { x, y, width, height } = app.rectangle;
                        s.positioner.anchor_rect = Rectangle::<i32> {
                            x: x.max(1.) as i32,
                            y: y.max(1.) as i32,
                            width: width.max(1.) as i32,
                            height: height.max(1.) as i32,
                        };
                        s.positioner.size = None;
                        s
                    },
                    None,
                ));
                return Task::batch([open, self.tick()]);
            }
            Message::CloseRequested(id) => {
                if self.popup == Some(id) {
                    self.popup = None;
                    self.popup_open = false;
                }
            }
            Message::Rectangle(u) => match u {
                RectangleUpdate::Rectangle(r) => self.rectangle = r.1,
                RectangleUpdate::Init(t) => self.rectangle_tracker = Some(t),
            },
            Message::Surface(a) => return cosmic::task::message(cosmic::Action::Surface(a)),
            Message::Config(c) => {
                if c.net_iface != self.config.net_iface {
                    self.sampler.reset_net();
                }
                self.config = c;
            }
            Message::Show(item, v) => match item {
                Item::Cpu => self.save(AppletConfig::set_show_cpu, v, |c, v| c.show_cpu = v),
                Item::Temp => self.save(AppletConfig::set_show_temp, v, |c, v| c.show_temp = v),
                Item::Ram => self.save(AppletConfig::set_show_ram, v, |c, v| c.show_ram = v),
                Item::Net => self.save(AppletConfig::set_show_net, v, |c, v| c.show_net = v),
                Item::Disk => self.save(AppletConfig::set_show_disk, v, |c, v| c.show_disk = v),
                Item::Fan => self.save(AppletConfig::set_show_fan, v, |c, v| c.show_fan = v),
                Item::GpuFan => self.save(AppletConfig::set_show_gpu_fan, v, |c, v| c.show_gpu_fan = v),
                Item::Profile => self.save(AppletConfig::set_show_profile, v, |c, v| c.show_profile = v),
                Item::Gpu => self.save(AppletConfig::set_show_gpu, v, |c, v| c.show_gpu = v),
                Item::Battery => self.save(AppletConfig::set_show_battery, v, |c, v| c.show_battery = v),
            },
            Message::Refresh(i) => {
                if let Some(&ms) = REFRESH_CHOICES_MS.get(i) {
                    self.save(AppletConfig::set_refresh_ms, ms, |c, v| c.refresh_ms = v);
                }
            }
            Message::Icons(i) => {
                if i < ICON_MODE_LABELS.len() {
                    self.save(AppletConfig::set_icons, i as u8, |c, v| c.icons = v);
                }
            }
            Message::Size(i) => {
                if i < SIZE_PX.len() {
                    self.save(AppletConfig::set_size, i as u8, |c, v| c.size = v);
                }
            }
            Message::Interface(i) => {
                if let Some(name) = self.iface_values.get(i).cloned() {
                    self.save(AppletConfig::set_net_iface, name, |c, v| c.net_iface = v);
                    self.sampler.reset_net();
                }
            }
            Message::ShowTab(t) => self.tab = t,
            Message::OpenNexusCrate => {
                let close = self.popup.take().map(destroy_popup);
                self.popup_open = false;
                match self.token_tx.as_ref() {
                    Some(tx) => {
                        let _ = tx.send(TokenRequest { app_id: APP_ID.to_owned(), exec: NEXUS_CRATE.to_owned() });
                    }
                    None => launch_nexus_crate(None),
                }
                if let Some(t) = close {
                    return t;
                }
            }
            Message::Token(u) => match u {
                TokenUpdate::Init(tx) => self.token_tx = Some(tx),
                TokenUpdate::Finished => self.token_tx = None,
                TokenUpdate::ActivationToken { token, .. } => launch_nexus_crate(token),
            },
        }
        Task::none()
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            rectangle_tracker_subscription(0).map(|e| Message::Rectangle(e.1)),
            cosmic::iced::time::every(Duration::from_millis(u64::from(self.refresh_ms())))
                .map(|_| Message::Tick),
            activation_token_subscription(0).map(Message::Token),
            self.core.watch_config::<AppletConfig>(APP_ID).map(|u| Message::Config(u.config)),
        ])
    }

    fn view(&self) -> Element<'_, Message> {
        let horizontal = self.core.applet.is_horizontal();
        let content = self.panel_content(horizontal);
        let pad = self.core.applet.suggested_padding(true).0;
        let button = button::custom(content)
            .padding(if horizontal { [0, pad] } else { [pad, 0] })
            .on_press(Message::TogglePopup)
            .class(cosmic::theme::Button::AppletIcon);
        autosize::autosize(
            match self.rectangle_tracker.as_ref() {
                Some(t) => Element::from(t.container(0, button).ignore_bounds(true)),
                None => button.into(),
            },
            AUTOSIZE_ID.clone(),
        )
        .into()
    }

    fn view_window(&self, _id: window::Id) -> Element<'_, Message> {
        let Spacing { space_xxs, space_xs, space_s, .. } = theme::active().cosmic().spacing;

        // Sensors | Settings switch, always at the top.
        let tab = |label: &'static str, t: Tab| -> Element<'_, Message> {
            let b = if self.tab == t { button::suggested(label) } else { button::text(label) };
            b.width(Length::Fill).on_press(Message::ShowTab(t)).into()
        };
        let tabs = row![tab("Sensors", Tab::Sensors), tab("Settings", Tab::Settings)]
            .spacing(space_xs)
            .padding([space_xxs, space_s]);

        let body = match self.tab {
            Tab::Sensors => self.sensors_view(),
            Tab::Settings => self.settings_view(),
        };
        // Never taller than a small screen: the view scrolls instead.
        let scroll = container(scrollable::vertical(body).width(Length::Fill)).max_height(POPUP_SCROLL_MAX);

        let mut content = column![tabs, scroll].padding([space_xxs, 0]);
        if self.tab == Tab::Sensors && Path::new(NEXUS_CRATE).exists() {
            content = content
                .push(padded_control(divider::horizontal::default()).padding([space_xxs, space_s]))
                .push(menu_button(text::body("Open Nexus Crate").width(Length::Fill)).on_press(Message::OpenNexusCrate));
        }

        // A solid layer: the panel's popup follows a translucent theme, which
        // made the text hard to read over busy windows.
        let solid = container(content).class(cosmic::theme::Container::custom(|t: &cosmic::Theme| {
            let c = t.cosmic();
            let bg = c.background(false);
            let mut base: Color = bg.base.into();
            base.a = 1.0;
            container::Style {
                text_color: Some(bg.on.into()),
                icon_color: Some(bg.on.into()),
                background: Some(base.into()),
                border: Border { radius: c.corner_radii.radius_m.into(), ..Default::default() },
                ..Default::default()
            }
        }));
        self.core.applet.popup_container(solid).into()
    }

    fn style(&self) -> Option<cosmic::iced::theme::Style> {
        Some(cosmic::applet::style())
    }
}

fn launch_nexus_crate(token: Option<String>) {
    let mut cmd = std::process::Command::new(NEXUS_CRATE);
    if let Some(t) = token {
        cmd.env("XDG_ACTIVATION_TOKEN", &t).env("DESKTOP_STARTUP_ID", &t);
    }
    match cmd.spawn() {
        // Reap it when it exits, so it doesn't linger as a zombie.
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(e) => eprintln!("nexus-crate-applet: could not start {NEXUS_CRATE}: {e}"),
    }
}
