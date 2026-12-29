//! The device list: one card per device with its connection status. A device
//! with several channels (NVR / Home Hub) unfolds to list them by name; a
//! click on a channel, or on the card of a single camera, plays it. Colours
//! are whatever the active theme gives the standard `success`/`warning`/
//! `error`/`dim-label` classes.

use crate::ui::device_store::{BatteryReading, Device};
use gtk4::prelude::*;
use gtk4::{
    Box as GtkBox, Button, Frame, GestureClick, Image, Label, ListBox, ListBoxRow, MenuButton,
    Orientation, Popover, ScrolledWindow, SelectionMode, ToggleButton,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Debug, Clone)]
pub enum Status {
    Connecting,
    Connected,
    OnDemand,
    /// Could not connect (or the connection dropped); the reason is the
    /// tooltip.
    Failed(String),
    /// No usable password.
    LoginNeeded(String),
}

type ChannelHandler = Box<dyn Fn(&str, u8)>;

pub struct Handlers {
    pub on_add: Box<dyn Fn()>,
    /// Click on the card itself.
    pub on_select: Box<dyn Fn(&str)>,
    /// Click on one of its channels.
    pub on_channel: ChannelHandler,
    /// "Device settings…" in the card's menu.
    pub on_settings: Box<dyn Fn(&str)>,
    pub on_relogin: Box<dyn Fn(&str)>,
    pub on_toggle_on_demand: Box<dyn Fn(&str)>,
    pub on_remove: Box<dyn Fn(&str)>,
    /// "Try other live view requests…" in the card's menu.
    pub on_trial: Box<dyn Fn(&str)>,
}

struct Card {
    row: ListBoxRow,
    name: Label,
    dot: Label,
    status: Label,
    battery: GtkBox,
    battery_icon: Image,
    battery_percent: Label,
    on_demand_idle: Cell<bool>,
    /// The menu's "Device settings…" entry, sensitive only while the
    /// device is connected.
    settings: Button,
    on_demand: Button,
    /// The menu's "Try other live view requests…" entry: shown while the
    /// diagnostic log is on, sensitive after the device refused live view.
    trial: Button,
    unfold: ToggleButton,
    channel_list: GtkBox,
    /// The channel buttons, in list order, with their channel numbers.
    channel_buttons: Rc<RefCell<Vec<(u8, ToggleButton)>>>,
    /// The channel being watched (or last watched): what the folded list
    /// shows.
    current: Rc<Cell<u8>>,
}

/// A cached battery reading replaces the idle battery-powered caption.
/// Active, failed and login-required states remain visible beside it.
fn show_connection_status(on_demand_idle: bool, has_battery: bool) -> bool {
    !on_demand_idle || !has_battery
}

impl Card {
    fn update_status_visibility(&self) {
        let visible = show_connection_status(self.on_demand_idle.get(), self.battery.get_visible());
        self.dot.set_visible(visible);
        self.status.set_visible(visible);
    }
}

/// Folded, only the current channel shows; unfolded, all of them.
fn show_channels(buttons: &[(u8, ToggleButton)], unfolded: bool, current: u8) {
    let shown = if buttons.iter().any(|(id, _)| *id == current) {
        Some(current)
    } else {
        buttons.first().map(|(id, _)| *id)
    };
    for (id, button) in buttons {
        button.set_visible(unfolded || Some(*id) == shown);
    }
    if std::env::var("REOLING_DEBUG_UI").is_ok() {
        eprintln!(
            "UI show_channels: {} buttons, unfolded={unfolded} current={current} shown={shown:?}",
            buttons.len()
        );
    }
}

pub struct Sidebar {
    root: GtkBox,
    list: ListBox,
    cards: RefCell<HashMap<String, Card>>,
    handlers: Handlers,
    /// Whether the cards' menus show the trial entry (see `set_trials_shown`).
    trials_shown: Cell<bool>,
}

/// The connected dot in the theme's accent colour. The colour is the
/// theme's own named one, not ours.
///
/// A card's menu is a child of its row, and Mint-Y (Linux Mint 22) colours every flat button inside a selected row
/// white (`row:selected button.flat`), the menu's entries included: white on the menu's white. The entries
/// therefore name the theme's ordinary text colour, and its dimmed one while they cannot be used.
const DOT_CSS: &str = ".status-connected { color: @theme_selected_bg_color; } \
                       popover.card-menu button, popover.card-menu button label { color: @theme_fg_color; } \
                       popover.card-menu button:disabled, popover.card-menu button:disabled label \
                       { color: @insensitive_fg_color; } \
                       .battery-high { color: @success_color; } \
                       .battery-medium { color: @warning_color; } \
                       .battery-low { color: @error_color; }";

fn on_demand_label(enabled: bool) -> &'static str {
    if enabled { "Battery powered: On" } else { "Battery powered: Off" }
}

/// Theme icon names (Adwaita and KDE/Breeze) for the reported level.
fn battery_icons(status: reoling::BatteryStatus) -> (String, String) {
    let level = ((u16::from(status.percent.min(100)) + 5) / 10) * 10;
    match status.charge {
        reoling::BatteryCharge::Charging if level == 100 => (
            "battery-level-100-plugged-in-symbolic".into(),
            "battery-100-charging-symbolic".into(),
        ),
        reoling::BatteryCharge::Charging => (
            format!("battery-level-{level}-charging-symbolic"),
            format!("battery-{level:03}-charging-symbolic"),
        ),
        reoling::BatteryCharge::Complete if level == 100 => (
            "battery-level-100-charged-symbolic".into(),
            "battery-100-charging-symbolic".into(),
        ),
        _ => (format!("battery-level-{level}-symbolic"), format!("battery-{level:03}-symbolic")),
    }
}

fn battery_color(percent: u8) -> &'static str {
    match percent {
        0..=20 => "battery-low",
        21..=49 => "battery-medium",
        _ => "battery-high",
    }
}

impl Sidebar {
    pub fn new(handlers: Handlers) -> Rc<Self> {
        let root = GtkBox::new(Orientation::Vertical, 8);
        root.set_size_request(260, -1);

        let head = GtkBox::new(Orientation::Horizontal, 8);
        head.set_margin_top(8);
        head.set_margin_start(12);
        head.set_margin_end(8);
        let title = Label::new(Some("Devices"));
        title.add_css_class("title-4");
        title.set_hexpand(true);
        title.set_halign(gtk4::Align::Start);
        let add = Button::from_icon_name("list-add-symbolic");
        add.set_tooltip_text(Some("Add device"));
        add.add_css_class("flat");
        head.append(&title);
        head.append(&add);
        root.append(&head);

        let provider = gtk4::CssProvider::new();
        provider.load_from_data(DOT_CSS);
        if let Some(display) = gtk4::gdk::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }

        let list = ListBox::new();
        list.set_selection_mode(SelectionMode::Single);
        list.add_css_class("navigation-sidebar");
        let scroller = ScrolledWindow::builder().vexpand(true).child(&list).build();
        scroller.set_hscrollbar_policy(gtk4::PolicyType::Never);
        root.append(&scroller);

        let cards = RefCell::new(HashMap::new());
        let this = Rc::new(Self { root, list, cards, handlers, trials_shown: Cell::new(false) });

        let weak = Rc::downgrade(&this);
        add.connect_clicked(move |_| {
            if let Some(s) = weak.upgrade() {
                (s.handlers.on_add)();
            }
        });
        this
    }

    pub fn widget(&self) -> &GtkBox {
        &self.root
    }

    pub fn add_device(self: &Rc<Self>, device: &Device) {
        let row = ListBoxRow::new();
        row.set_activatable(false);

        let card = GtkBox::new(Orientation::Vertical, 4);
        card.set_margin_top(6);
        card.set_margin_bottom(6);
        card.set_margin_start(8);
        card.set_margin_end(8);

        // Header and status: a click anywhere on them selects the device.
        let head = GtkBox::new(Orientation::Vertical, 4);
        let title_row = GtkBox::new(Orientation::Horizontal, 4);
        let unfold = ToggleButton::new();
        unfold.set_icon_name("pan-end-symbolic");
        unfold.add_css_class("flat");
        unfold.set_tooltip_text(Some("Channels"));
        unfold.set_visible(false);
        let name = Label::new(Some(&device.name));
        name.add_css_class("heading");
        name.set_halign(gtk4::Align::Start);
        name.set_hexpand(true);
        name.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        title_row.append(&name);

        let menu = MenuButton::new();
        menu.set_icon_name("emblem-system-symbolic");
        menu.add_css_class("flat");
        let popover = Popover::new();
        popover.add_css_class("card-menu");
        let menu_box = GtkBox::new(Orientation::Vertical, 2);
        let settings = Button::with_label("Device settings…");
        let relogin = Button::with_label("Change login…");
        let on_demand = Button::with_label(on_demand_label(device.connect_on_demand()));
        on_demand.add_css_class("flat");
        on_demand.set_tooltip_text(Some("Enable for battery-powered cameras to connect only while using the device"));
        let remove = Button::with_label("Remove device");
        let trial = Button::with_label("Try other live view requests…");
        trial.add_css_class("flat");
        trial.set_sensitive(false);
        trial.set_visible(self.trials_shown.get());
        trial.set_tooltip_text(Some(
            "Asks the camera for live video in the other ways Reoling knows and writes the answers to the \
             diagnostic log",
        ));
        settings.add_css_class("flat");
        settings.set_sensitive(false);
        settings.set_tooltip_text(Some("The settings of a connected device"));
        relogin.add_css_class("flat");
        remove.add_css_class("flat");
        menu_box.append(&settings);
        menu_box.append(&relogin);
        menu_box.append(&on_demand);
        menu_box.append(&trial);
        menu_box.append(&remove);
        popover.set_child(Some(&menu_box));
        menu.set_popover(Some(&popover));
        title_row.append(&menu);
        head.append(&title_row);

        let status_row = GtkBox::new(Orientation::Horizontal, 6);
        let dot = Label::new(Some("●"));
        let status = Label::new(None);
        status.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        status.set_halign(gtk4::Align::Start);
        let battery = GtkBox::new(Orientation::Horizontal, 4);
        let battery_icon = Image::new();
        battery_icon.set_pixel_size(18);
        let battery_percent = Label::new(None);
        battery.append(&battery_icon);
        battery.append(&battery_percent);
        battery.set_visible(false);
        status_row.append(&battery);
        status_row.append(&dot);
        status_row.append(&status);
        head.append(&status_row);
        card.append(&head);

        // The channels, with the fold arrow beside them.
        let channel_list = GtkBox::new(Orientation::Vertical, 2);
        channel_list.set_hexpand(true);
        let channel_area = GtkBox::new(Orientation::Horizontal, 4);
        channel_area.append(&channel_list);
        unfold.set_valign(gtk4::Align::Start);
        channel_area.append(&unfold);
        card.append(&channel_area);
        let channel_buttons: Rc<RefCell<Vec<(u8, ToggleButton)>>> = Rc::default();
        let current = Rc::new(Cell::new(device.channel));

        let frame = Frame::new(None);
        frame.set_child(Some(&card));
        frame.set_margin_top(4);
        frame.set_margin_bottom(4);
        row.set_child(Some(&frame));
        self.list.append(&row);

        let key = device.key.clone();
        let weak = Rc::downgrade(self);
        let click = GestureClick::new();
        click.connect_released(move |_, _, _, _| {
            if let Some(s) = weak.upgrade() {
                (s.handlers.on_select)(&key);
            }
        });
        head.add_controller(click);

        let (buttons, watched) = (Rc::clone(&channel_buttons), Rc::clone(&current));
        unfold.connect_toggled(move |t| {
            show_channels(&buttons.borrow(), t.is_active(), watched.get());
            t.set_icon_name(if t.is_active() { "pan-down-symbolic" } else { "pan-end-symbolic" });
        });

        let key = device.key.clone();
        let weak = Rc::downgrade(self);
        let pop = popover.clone();
        settings.connect_clicked(move |_| {
            pop.popdown();
            if let Some(s) = weak.upgrade() {
                (s.handlers.on_settings)(&key);
            }
        });
        let key = device.key.clone();
        let weak = Rc::downgrade(self);
        let pop = popover.clone();
        relogin.connect_clicked(move |_| {
            pop.popdown();
            if let Some(s) = weak.upgrade() {
                (s.handlers.on_relogin)(&key);
            }
        });
        let key = device.key.clone();
        let weak = Rc::downgrade(self);
        let pop = popover.clone();
        on_demand.connect_clicked(move |_| {
            pop.popdown();
            if let Some(s) = weak.upgrade() {
                (s.handlers.on_toggle_on_demand)(&key);
            }
        });
        let key = device.key.clone();
        let weak = Rc::downgrade(self);
        let pop = popover.clone();
        trial.connect_clicked(move |_| {
            pop.popdown();
            if let Some(s) = weak.upgrade() {
                (s.handlers.on_trial)(&key);
            }
        });
        let key = device.key.clone();
        let weak = Rc::downgrade(self);
        remove.connect_clicked(move |_| {
            if let Some(s) = weak.upgrade() {
                (s.handlers.on_remove)(&key);
            }
        });

        self.cards.borrow_mut().insert(
            device.key.clone(),
            Card {
                row,
                name,
                dot,
                status,
                battery,
                battery_icon,
                battery_percent,
                on_demand_idle: Cell::new(false),
                settings,
                on_demand,
                trial,
                unfold,
                channel_list,
                channel_buttons,
                current,
            },
        );
        let status = if device.connect_on_demand() { Status::OnDemand } else { Status::Failed("Not connected yet".to_string()) };
        self.set_status(&device.key, &status);
        self.set_battery(&device.key, device.visible_battery());
    }

    pub fn remove_device(&self, key: &str) {
        if let Some(card) = self.cards.borrow_mut().remove(key) {
            self.list.remove(&card.row);
        }
    }

    /// Highlights the device's card (the one being watched).
    pub fn select(&self, key: &str) {
        if let Some(card) = self.cards.borrow().get(key) {
            self.list.select_row(Some(&card.row));
        }
    }

    pub fn set_name(&self, key: &str, name: &str) {
        if let Some(card) = self.cards.borrow().get(key) {
            card.name.set_text(name);
        }
    }

    /// Whether the card's menu offers the device's own settings (a
    /// connected device).
    pub fn set_settings_available(&self, key: &str, available: bool) {
        if let Some(card) = self.cards.borrow().get(key) {
            card.settings.set_sensitive(available);
        }
    }

    /// Whether the card's menu can start a trial now (the device refused
    /// live view, and no trial runs).
    pub fn set_trial_available(&self, key: &str, available: bool) {
        if let Some(card) = self.cards.borrow().get(key) {
            card.trial.set_sensitive(available);
        }
    }

    /// Shows the trial entry in every card's menu while the diagnostic log
    /// is on.
    pub fn set_trials_shown(&self, shown: bool) {
        self.trials_shown.set(shown);
        for card in self.cards.borrow().values() {
            card.trial.set_visible(shown);
        }
    }

    pub fn set_on_demand(&self, key: &str, enabled: bool) {
        if let Some(card) = self.cards.borrow().get(key) {
            card.on_demand.set_label(on_demand_label(enabled));
        }
    }

    pub fn set_battery(&self, key: &str, reading: Option<BatteryReading>) {
        let cards = self.cards.borrow();
        let Some(card) = cards.get(key) else { return };
        card.battery.set_visible(reading.is_some());
        card.update_status_visibility();
        if let Some(reading) = reading {
            let charge = match reading.status.charge {
                reoling::BatteryCharge::Charging => "Charging",
                reoling::BatteryCharge::Complete => "Charged",
                reoling::BatteryCharge::Discharging => "Discharging",
                reoling::BatteryCharge::Unknown => "Charging status unknown",
            };
            let (icon, fallback) = battery_icons(reading.status);
            let theme = gtk4::IconTheme::for_display(&card.battery.display());
            let name = if theme.has_icon(&icon) || !theme.has_icon(&fallback) { &icon } else { &fallback };
            card.battery_icon.set_icon_name(Some(name));
            for class in ["battery-low", "battery-medium", "battery-high"] {
                card.battery_icon.remove_css_class(class);
            }
            card.battery_icon.add_css_class(battery_color(reading.status.percent));
            card.battery_percent.set_text(&format!("{}%", reading.status.percent));
            let date = gtk4::glib::DateTime::from_unix_local(reading.observed_at)
                .and_then(|date| date.format("%d %b %Y %H:%M"))
                .map(|text| text.to_string()).unwrap_or_else(|_| "Unknown time".to_string());
            card.battery.set_tooltip_text(Some(&format!("Battery {}% · {charge}\nLast read {date}", reading.status.percent)));
        } else {
            card.battery.set_tooltip_text(None);
        }
    }

    pub fn set_status(&self, key: &str, status: &Status) {
        let cards = self.cards.borrow();
        let Some(card) = cards.get(key) else { return };
        let (connected, text, tooltip) = match status {
            Status::Connecting => (false, "Connecting…", None),
            Status::Connected => (true, "Connected", None),
            Status::OnDemand => (false, "Battery powered", Some("Click to connect")),
            Status::Failed(reason) => (false, "Not connected", Some(reason.as_str())),
            Status::LoginNeeded(reason) => (false, "Login required", Some(reason.as_str())),
        };
        if std::env::var("REOLING_DEBUG_UI").is_ok() {
            eprintln!("UI set_status {key}: {status:?}");
        }
        card.dot.remove_css_class("dim-label");
        card.dot.remove_css_class("status-connected");
        card.status.remove_css_class("dim-label");
        if connected {
            card.dot.add_css_class("status-connected");
        } else {
            card.dot.add_css_class("dim-label");
            card.status.add_css_class("dim-label");
        }
        card.status.set_text(text);
        card.status.set_tooltip_text(tooltip);
        card.on_demand_idle.set(matches!(status, Status::OnDemand));
        card.update_status_visibility();
    }

    /// Lists the device's connected channels by name under its card. Without
    /// any, the card stays a plain single-camera card.
    pub fn set_channels(
        self: &Rc<Self>,
        key: &str,
        channels: &[reoling::ChannelInfo],
        current: u8,
    ) {
        let cards = self.cards.borrow();
        let Some(card) = cards.get(key) else { return };
        let online: Vec<&reoling::ChannelInfo> = channels.iter().filter(|c| c.online).collect();
        while let Some(child) = card.channel_list.first_child() {
            card.channel_list.remove(&child);
        }
        let mut buttons = Vec::new();
        for channel in &online {
            let label = if channel.name.is_empty() {
                format!("Channel {}", u16::from(channel.channel_id) + 1)
            } else {
                channel.name.clone()
            };
            let button = ToggleButton::new();
            let text = Label::new(Some(&label));
            text.set_halign(gtk4::Align::Start);
            text.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            button.set_child(Some(&text));
            button.add_css_class("flat");
            button.set_active(channel.channel_id == current);
            let (id, k) = (channel.channel_id, key.to_string());
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(s) = weak.upgrade() {
                    (s.handlers.on_channel)(&k, id);
                }
            });
            card.channel_list.append(&button);
            buttons.push((channel.channel_id, button));
        }
        card.unfold.set_visible(!online.is_empty());
        card.current.set(current);
        show_channels(&buttons, card.unfold.is_active(), current);
        *card.channel_buttons.borrow_mut() = buttons;
    }

    /// Marks the channel being watched.
    pub fn mark_channel(&self, key: &str, channel: u8) {
        if let Some(card) = self.cards.borrow().get(key) {
            card.current.set(channel);
            let buttons = card.channel_buttons.borrow();
            for (id, button) in buttons.iter() {
                button.set_active(*id == channel);
            }
            show_channels(&buttons, card.unfold.is_active(), channel);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{battery_color, battery_icons, show_connection_status};
    use reoling::{BatteryCharge, BatteryStatus};

    #[test]
    fn battery_reading_replaces_only_the_idle_on_demand_status() {
        assert!(!show_connection_status(true, true));
        assert!(show_connection_status(true, false));
        assert!(show_connection_status(false, true));
        assert!(show_connection_status(false, false));
    }

    #[test]
    fn battery_indicator_uses_level_and_charging_icons_and_colors() {
        let icon = |percent, charge| battery_icons(BatteryStatus { percent, charge });
        assert_eq!(icon(0, BatteryCharge::Discharging), ("battery-level-0-symbolic".into(), "battery-000-symbolic".into()));
        assert_eq!(icon(54, BatteryCharge::Charging), ("battery-level-50-charging-symbolic".into(), "battery-050-charging-symbolic".into()));
        assert_eq!(icon(97, BatteryCharge::Charging), ("battery-level-100-plugged-in-symbolic".into(), "battery-100-charging-symbolic".into()));
        assert_eq!(icon(100, BatteryCharge::Complete).0, "battery-level-100-charged-symbolic");
        assert_eq!(icon(98, BatteryCharge::Unknown).0, "battery-level-100-symbolic");
        for (percent, expected) in [(0, "battery-low"), (20, "battery-low"), (21, "battery-medium"), (49, "battery-medium"), (50, "battery-high"), (100, "battery-high")] {
            assert_eq!(battery_color(percent), expected);
        }
    }
}
