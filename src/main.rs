#![cfg_attr(
    all(windows, not(test), not(debug_assertions)),
    windows_subsystem = "windows"
)]

use bb10_bar_installer::{catalog, device, modules};

use std::{cell::Cell, collections::HashSet, path::PathBuf, rc::Rc, thread};

use fltk::{
    app,
    browser::HoldBrowser,
    button::{Button, CheckButton},
    dialog::{self, FileDialog, FileDialogAction, FileDialogType},
    draw,
    enums::{Align, CallbackTrigger, Color, ColorDepth, Event, Font, FrameType, LabelType},
    frame::Frame,
    group::{Group, Scroll, ScrollType, Tabs},
    image::{PngImage, RgbImage, SvgImage},
    input::Input,
    prelude::*,
    window::Window,
};

use catalog::{Catalog, CatalogItem};
use device::{Handset, InstallEvent};
use modules::MODULE_ICON_SIZE;

const APP_TITLE: &str = "BlackCurrant Installer";
const BRAND_PNG: &[u8] = include_bytes!("../assets/blackcurrant.png");
const SHELL: Color = Color::from_hex(0xf6f7fa);
const WHITE: Color = Color::White;
const INK: Color = Color::from_hex(0x1b2233);
const MUTED: Color = Color::from_hex(0x525d73);
const BORDER: Color = Color::from_hex(0xd9deea);
const FIELD_BORDER: Color = Color::from_hex(0xa6afc3);
const ACCENT: Color = Color::from_hex(0x563c82);
const ACCENT_HOVER: Color = Color::from_hex(0x432d69);
const ROW_SELECTED: Color = Color::from_hex(0xeee9f7);
const HOVER: Color = Color::from_hex(0xf1eef7);
const GOOD: Color = Color::from_hex(0x276045);
const ALERT: Color = Color::from_hex(0x8e3e32);
const MARGIN: i32 = 28;
const ROW_HEIGHT: i32 = 43;
const MODULE_ROW_HEIGHT: i32 = 86;
const SCROLLBAR: i32 = 12;
const PACKAGE_MARK: i32 = 26;
const PACKAGE_NAME_X: i32 = 78;
const CONTROL_GAP: i32 = 8;
const CONTROL_PADDING: i32 = 14;
const CONTROL_ICON: i32 = 18;

enum Message {
    TabChanged,
    RefreshModules,
    ModulesLoaded(Result<Vec<modules::Module>, String>),
    ModuleSelected(usize),
    ChooseIdentity,
    InstallModule,
    ModuleProgress(String),
    ModuleFinished(Result<(), String>),
    ChangeFolder,
    Refresh,
    SelectAll,
    ClearSelection,
    SelectionChanged(usize),
    FocusRow(usize),
    AddressChanged,
    FindHandset,
    HandsetsFound {
        previous_address: String,
        result: Result<Vec<Handset>, String>,
    },
    Install,
    Close,
    Layout,
    Reveal,
    Scanned(Result<Catalog, String>),
    HandsetChecked(Result<Handset, String>),
    PasswordNeeded(std::sync::mpsc::Sender<Option<String>>),
    Progress(Option<usize>, InstallEvent),
    Finished,
}

struct Row {
    band: Frame,
    check: Option<CheckButton>,
    icon: Frame,
    name: Frame,
    version: Frame,
    source: Frame,
    result: Frame,
    rule: Frame,
}

impl Row {
    fn new(index: usize, item: &CatalogItem, sender: app::Sender<Message>) -> Self {
        let band = fill(WHITE);
        let name = display(&item.name);
        let check = if item.package.is_some() {
            let mut check = CheckButton::default();
            check.set_label(&name);
            check.set_label_type(LabelType::None);
            check.set_label_size(16);
            check.set_selection_color(ACCENT);
            check.set_align(Align::Inside | Align::Left | Align::Clip);
            check.set_tooltip(&name);
            check.set_callback(move |_| sender.send(Message::SelectionChanged(index)));
            check.handle(move |_, event| {
                if event == Event::Focus {
                    sender.send(Message::FocusRow(index));
                }
                false
            });
            Some(check)
        } else {
            None
        };
        let icon = package_mark(item);
        let mut name_label = text(
            &name,
            14,
            if check.is_some() { INK } else { MUTED },
            Font::HelveticaBold,
        );
        name_label.set_tooltip(&name);
        let version = cell(if item.version.is_empty() {
            "—"
        } else {
            &item.version
        });
        let source = cell(&item.source);
        let result = cell("");
        let rule = fill(BORDER);
        let mut row = Self {
            band,
            check,
            icon,
            name: name_label,
            version,
            source,
            result,
            rule,
        };
        row.set_result(&item.status);
        row
    }

    fn selected(&self) -> bool {
        self.check.as_ref().is_some_and(|check| check.value())
    }

    fn set_selected(&mut self, selected: bool) {
        if let Some(check) = &mut self.check {
            check.set_value(selected);
            self.paint_selection();
        }
    }

    fn paint_selection(&mut self) {
        self.band
            .set_color(if self.selected() { ROW_SELECTED } else { WHITE });
        self.band.redraw();
    }

    fn set_result(&mut self, result: &str) {
        let detail = display(result);
        let label = if self.check.is_some() {
            detail.as_str()
        } else if result.starts_with("Unsupported AutoRoot") {
            "AutoRoot add-on"
        } else if result.to_ascii_lowercase().contains("unsupported") {
            "Unsupported"
        } else {
            "Unavailable"
        };
        self.result.set_label(label);
        self.result.set_tooltip(&detail);
        let color = match result {
            "Installed" | "Device accepted" | "Already installed" | "Newer version installed" => {
                GOOD
            }
            "Rejected" | "Unconfirmed" => ALERT,
            _ if self.check.is_none() => ALERT,
            _ => MUTED,
        };
        self.result.set_label_color(color);
    }

    fn layout(&mut self, x: i32, y: i32, width: i32, columns: [i32; 4]) {
        self.band.resize(x, y, width, ROW_HEIGHT);
        self.rule.resize(x, y + ROW_HEIGHT - 1, width, 1);
        if let Some(check) = &mut self.check {
            check.resize(x + 14, y + 3, 25, ROW_HEIGHT - 7);
        }
        self.icon.resize(
            x + 42,
            y + (ROW_HEIGHT - PACKAGE_MARK) / 2,
            PACKAGE_MARK,
            PACKAGE_MARK,
        );
        self.name.resize(
            x + PACKAGE_NAME_X,
            y,
            columns[1] - PACKAGE_NAME_X - 9,
            ROW_HEIGHT,
        );
        self.version
            .resize(x + columns[1], y, columns[2] - columns[1] - 14, ROW_HEIGHT);
        self.source
            .resize(x + columns[2], y, columns[3] - columns[2] - 14, ROW_HEIGHT);
        self.result
            .resize(x + columns[3], y, width - columns[3] - 14, ROW_HEIGHT);
    }
}

struct ModuleRow {
    group: Group,
    band: Frame,
    icon: Frame,
    name: Frame,
    summary: Frame,
    version: Frame,
    state: Frame,
    rule: Frame,
    click: Button,
}

impl ModuleRow {
    fn new(index: usize, module: &modules::Module, sender: app::Sender<Message>) -> Self {
        let mut group = Group::default();
        group.begin();
        let band = fill(WHITE);
        let icon = match &module.icon {
            Some(modules::ModuleIcon::Png(icon)) => {
                RgbImage::new(&icon.rgba, icon.width, icon.height, ColorDepth::Rgba8)
                    .ok()
                    .map(|image| image_mark(image, MODULE_ICON_SIZE))
            }
            Some(modules::ModuleIcon::Svg(svg)) => SvgImage::from_data(svg)
                .ok()
                .map(|image| image_mark(image, MODULE_ICON_SIZE)),
            None => None,
        }
        .unwrap_or_else(|| brand_mark(MODULE_ICON_SIZE));
        let name = text(&display(&module.name), 15, INK, Font::HelveticaBold);
        let mut summary = text(&display(&module.summary), 13, MUTED, Font::Helvetica);
        summary.set_align(Align::Inside | Align::Left | Align::Wrap);
        let version = text(
            &format!("v{}", display(&module.version)),
            13,
            INK,
            Font::HelveticaBold,
        );
        let state = text(
            if module.artifact.is_some() {
                "Available"
            } else {
                "Source only"
            },
            12,
            MUTED,
            Font::Helvetica,
        );
        let rule = fill(BORDER);
        let mut click = Button::default();
        click.set_frame(FrameType::NoBox);
        click.set_tooltip(&format!("{} — {}", module.name, module.summary));
        click.set_callback(move |_| sender.send(Message::ModuleSelected(index)));
        group.end();
        Self {
            group,
            band,
            icon,
            name,
            summary,
            version,
            state,
            rule,
            click,
        }
    }

    fn layout(&mut self, x: i32, y: i32, width: i32) {
        self.group.resize(x, y, width, MODULE_ROW_HEIGHT);
        self.band.resize(x, y, width, MODULE_ROW_HEIGHT);
        self.icon
            .resize(x + 13, y + 18, MODULE_ICON_SIZE, MODULE_ICON_SIZE);
        self.name.resize(x + 75, y + 9, width - 179, 24);
        self.summary.resize(x + 75, y + 34, width - 94, 38);
        self.version.resize(x + width - 97, y + 10, 87, 22);
        self.state.resize(x + 75, y + 70, width - 90, 14);
        self.rule.resize(x, y + MODULE_ROW_HEIGHT - 1, width, 1);
        self.click.resize(x, y, width, MODULE_ROW_HEIGHT);
    }

    fn set_selected(&mut self, selected: bool) {
        self.band
            .set_color(if selected { ROW_SELECTED } else { WHITE });
        self.band.redraw();
    }
}

struct Ui {
    window: Window,
    brand: Frame,
    title: Frame,
    tabs: Tabs,
    bar_panel: Group,
    module_panel: Group,
    module_refresh: Button,
    module_heading: Frame,
    module_list: Scroll,
    module_row_group: Group,
    module_rows: Vec<ModuleRow>,
    selected_module: Option<usize>,
    module_details: Frame,
    module_status: Frame,
    module_address_label: Frame,
    module_address: Input,
    module_identity_label: Frame,
    module_identity: Input,
    module_choose_identity: Button,
    module_install: Button,
    module_busy: bool,
    modules: Vec<modules::Module>,
    modules_loaded: bool,
    modules_loading: bool,
    folder_label: Frame,
    folder_value: Frame,
    change: Button,
    refresh: Button,
    package_label: Frame,
    select_all: Button,
    clear: Button,
    list_border: Frame,
    header_band: Frame,
    column_labels: [Frame; 4],
    list: Scroll,
    row_group: Group,
    empty_title: Frame,
    empty_detail: Frame,
    footer_rule: Frame,
    handset_surface: Frame,
    handset_picture: Frame,
    address_label: Frame,
    address: Input,
    find_handset: Button,
    handset_info: Frame,
    summary: Frame,
    install: Button,
    status: Frame,
    progress_track: Frame,
    progress_fill: Frame,
    progress: Option<u8>,
    folder: PathBuf,
    catalog: Option<Catalog>,
    rows: Vec<Row>,
    batch: Vec<usize>,
    busy: bool,
    finding: bool,
    startup_discovery_pending: bool,
    detected_address: Option<String>,
    sender: app::Sender<Message>,
}

impl Ui {
    fn tab_changed(&mut self) {
        if self
            .tabs
            .value()
            .is_some_and(|group| group.label() == "Online modules")
            && !self.modules_loaded
            && !self.modules_loading
        {
            self.refresh_modules();
        }
    }

    fn refresh_modules(&mut self) {
        if self.modules_loading {
            return;
        }
        self.modules_loading = true;
        self.module_status.set_label("Loading online registry…");
        enabled(&mut self.module_refresh, false);
        let sender = self.sender;
        if thread::Builder::new()
            .spawn(move || sender.send(Message::ModulesLoaded(modules::fetch_registry())))
            .is_err()
        {
            self.modules_loading = false;
            self.module_status
                .set_label("Could not start the registry request.");
            enabled(&mut self.module_refresh, true);
        }
    }

    fn modules_loaded(&mut self, result: Result<Vec<modules::Module>, String>) {
        self.modules_loading = false;
        enabled(&mut self.module_refresh, true);
        match result {
            Ok(modules) => {
                self.modules = modules;
                self.modules_loaded = true;
                self.selected_module = None;
                self.module_row_group.clear();
                self.module_rows.clear();
                self.module_row_group.begin();
                self.module_rows = self
                    .modules
                    .iter()
                    .enumerate()
                    .map(|(index, module)| ModuleRow::new(index, module, self.sender))
                    .collect();
                self.module_row_group.end();
                self.module_list.scroll_to(0, 0);
                self.layout_module_rows();
                enabled(&mut self.module_install, false);
                self.module_status.set_label(&format!(
                    "{} module(s) in the online registry",
                    self.modules.len()
                ));
                self.module_details
                    .set_label("Select a module to see its details.");
            }
            Err(error) => self.module_status.set_label(&display(&error)),
        }
    }

    fn module_selected(&mut self, index: usize) {
        let Some(module) = self.modules.get(index) else {
            return;
        };
        self.selected_module = Some(index);
        for (row_index, row) in self.module_rows.iter_mut().enumerate() {
            row.set_selected(row_index == index);
        }
        let availability = if module.artifact.is_some() {
            "Registry ZIP available · root SSH and AutoRoot v4 required."
        } else {
            "Source only · no installable artifact has been published."
        };
        self.module_details.set_label(&display(&format!(
            "{}\nVersion {} · {}\n\n{}\n\nFirmware: {}\nDevices: {}\nRequires: {}\n\nRisk: {}\n\n{}",
            module.name,
            module.version,
            module.state,
            module.summary,
            module.firmware.join(", "),
            module.devices.join(", "),
            module.requirements.join(", "),
            module.risk,
            availability,
        )));
        enabled(
            &mut self.module_install,
            module.artifact.is_some() && !self.module_busy,
        );
    }

    fn choose_identity(&mut self) {
        let mut chooser = FileDialog::new(FileDialogType::BrowseFile);
        chooser.set_title("Choose SSH private key");
        if matches!(chooser.try_show(), Ok(FileDialogAction::Success)) {
            self.module_identity
                .set_value(&chooser.filename().to_string_lossy());
        }
    }

    fn begin_module_install(&mut self) {
        let Some(module) = self
            .selected_module
            .and_then(|index| self.modules.get(index))
            .cloned()
        else {
            return;
        };
        let Some(artifact) = &module.artifact else {
            return;
        };
        let address = match self.module_address.value().trim().parse() {
            Ok(address) => address,
            Err(_) => {
                self.module_status
                    .set_label("Enter the handset's SSH IP address.");
                return;
            }
        };
        let identity = PathBuf::from(self.module_identity.value().trim());
        if !identity.is_file() {
            self.module_status
                .set_label("Choose an existing SSH private key.");
            return;
        }
        dialog::message_title("Confirm AutoRoot installation");
        if dialog::choice2_default(
            &format!(
                "Install {} {} on {}?\n\n{}\n\nFirmware: {}\nDevices: {}\nRequires: {}\n\nSHA-256: {}\n\nConfirm that this handset matches the listed firmware and device. AutoRoot v4 and a trusted root SSH host key must already be set up.",
                display(&module.name),
                display(&module.version),
                address,
                display(&module.risk),
                display(&module.firmware.join(", ")),
                display(&module.devices.join(", ")),
                display(&module.requirements.join(", ")),
                artifact.sha256,
            ),
            "Cancel",
            "Install module",
            "",
        ) != Some(1)
        {
            return;
        }
        self.module_busy = true;
        enabled(&mut self.module_install, false);
        enabled(&mut self.module_refresh, false);
        self.module_status
            .set_label("Starting module installation…");
        let sender = self.sender;
        let connection = modules::RootConnection { address, identity };
        if thread::Builder::new()
            .spawn(move || {
                let result = modules::install(&module, &connection, |status| {
                    sender.send(Message::ModuleProgress(status.into()))
                });
                sender.send(Message::ModuleFinished(result));
            })
            .is_err()
        {
            self.module_busy = false;
            enabled(&mut self.module_refresh, true);
            if let Some(index) = self.selected_module {
                self.module_selected(index);
            }
            self.module_status
                .set_label("Could not start module installation.");
        }
    }

    fn new(sender: app::Sender<Message>) -> Self {
        let mut window = Window::new(0, 0, 960, 720, APP_TITLE).center_screen();
        window.set_color(SHELL);
        window.set_icon(PngImage::from_data(BRAND_PNG).ok());
        window.set_callback(move |_| sender.send(Message::Close));
        window.resize_callback(move |_, _, _, _, _| sender.send(Message::Layout));

        let brand = brand_mark(43);
        let title = text(APP_TITLE, 26, INK, Font::HelveticaBold);
        let mut tabs = Tabs::new(MARGIN, 70, 904, 630, "");
        tabs.set_callback(move |_| sender.send(Message::TabChanged));
        tabs.begin();
        let mut bar_panel = Group::new(MARGIN, 101, 904, 599, "BAR installer");
        bar_panel.begin();
        let folder_label = text("BAR file", 13, MUTED, Font::HelveticaBold);
        let mut folder_value = text("  No BAR selected", 14, INK, Font::Helvetica);
        folder_value.set_frame(FrameType::DownBox);
        folder_value.set_color(WHITE);
        let change = action(
            "Choose BAR…",
            include_bytes!("../assets/actions/folder.png"),
            false,
            sender,
            || Message::ChangeFolder,
        );
        let refresh = action(
            "Recheck",
            include_bytes!("../assets/actions/refresh.png"),
            false,
            sender,
            || Message::Refresh,
        );
        let package_label = text("Selected BAR", 18, INK, Font::HelveticaBold);
        let mut select_all = action(
            "Select all",
            include_bytes!("../assets/actions/check.png"),
            false,
            sender,
            || Message::SelectAll,
        );
        let mut clear = action(
            "Clear selection",
            include_bytes!("../assets/actions/clear.png"),
            false,
            sender,
            || Message::ClearSelection,
        );
        select_all.hide();
        clear.hide();
        let list_border = fill(BORDER);
        let header_band = fill(HOVER);
        let column_labels = ["Package", "Version", "Source", "Result"]
            .map(|column| text(column, 13, MUTED, Font::HelveticaBold));

        let mut list = Scroll::default();
        list.set_frame(FrameType::FlatBox);
        list.set_color(WHITE);
        list.set_type(ScrollType::Vertical);
        list.set_scrollbar_size(SCROLLBAR);
        list.begin();
        let row_group = Group::default();
        row_group.end();
        list.end();
        let mut empty_title = text("", 16, INK, Font::HelveticaBold);
        let mut empty_detail = text("", 14, MUTED, Font::Helvetica);
        empty_title.set_align(Align::Inside | Align::Center);
        empty_detail.set_align(Align::Inside | Align::Center | Align::Wrap);

        let footer_rule = fill(BORDER);
        let handset_surface = fill(HOVER);
        let mut handset_picture = Frame::default();
        handset_picture.set_align(Align::Inside | Align::Center);
        set_handset_picture(&mut handset_picture, "");
        let address_label = text("USB handset IPv4", 12, MUTED, Font::HelveticaBold);
        let mut address = Input::default();
        address.set_frame(FrameType::DownBox);
        address.set_text_size(15);
        address.set_text_color(INK);
        address.set_tooltip("Enter the phone’s local address on the USB network");
        address.set_trigger(CallbackTrigger::Changed);
        address.set_callback(move |_| sender.send(Message::AddressChanged));
        let find_handset = action(
            "Find handset",
            include_bytes!("../assets/actions/search.png"),
            false,
            sender,
            || Message::FindHandset,
        );
        let handset_info = text(
            "Connect a BlackBerry 10 handset",
            16,
            INK,
            Font::HelveticaBold,
        );
        let mut summary = text("", 14, MUTED, Font::Helvetica);
        summary.set_align(Align::Inside | Align::Right | Align::Clip);
        summary.hide();
        let mut install = action(
            "Install BAR",
            include_bytes!("../assets/actions/install.png"),
            true,
            sender,
            || Message::Install,
        );
        install.set_deimage(
            PngImage::from_data(include_bytes!("../assets/actions/install-disabled.png")).ok(),
        );
        let status = text("", 13, MUTED, Font::Helvetica);
        let progress_track = fill(BORDER);
        let progress_fill = fill(ACCENT);
        bar_panel.end();
        let mut module_panel = Group::new(MARGIN, 101, 904, 599, "Online modules");
        module_panel.begin();
        let module_refresh = action(
            "Refresh registry",
            include_bytes!("../assets/actions/refresh.png"),
            false,
            sender,
            || Message::RefreshModules,
        );
        let module_heading = text(
            "Modules from BC Manager registry",
            18,
            INK,
            Font::HelveticaBold,
        );
        let mut module_list = Scroll::default();
        module_list.set_frame(FrameType::DownBox);
        module_list.set_color(WHITE);
        module_list.set_type(ScrollType::Vertical);
        module_list.set_scrollbar_size(SCROLLBAR);
        module_list.begin();
        let module_row_group = Group::default();
        module_row_group.end();
        module_list.end();
        let mut module_details = text(
            "Select a module to see its details.",
            14,
            INK,
            Font::Helvetica,
        );
        module_details.set_align(Align::Inside | Align::Left | Align::Top | Align::Wrap);
        let module_status = text("Loading online registry…", 13, MUTED, Font::Helvetica);
        let module_address_label = text("Root SSH address", 12, MUTED, Font::HelveticaBold);
        let mut module_address = Input::default();
        module_address.set_tooltip("Root SSH address of the connected handset");
        let module_identity_label = text("SSH private key", 12, MUTED, Font::HelveticaBold);
        let mut module_identity = Input::default();
        module_identity.set_tooltip("Path to the SSH private key; it is never uploaded");
        let module_choose_identity = action(
            "Choose key…",
            include_bytes!("../assets/actions/folder.png"),
            false,
            sender,
            || Message::ChooseIdentity,
        );
        let mut module_install = action(
            "Install module",
            include_bytes!("../assets/actions/install.png"),
            true,
            sender,
            || Message::InstallModule,
        );
        enabled(&mut module_install, false);
        module_panel.end();
        tabs.end();
        let _ = tabs.set_value(&module_panel);
        window.end();
        window.resizable(&tabs);
        window.size_range(760, 620, 0, 0);

        Self {
            window,
            brand,
            title,
            tabs,
            bar_panel,
            module_panel,
            module_refresh,
            module_heading,
            module_list,
            module_row_group,
            module_rows: Vec::new(),
            selected_module: None,
            module_details,
            module_status,
            module_address_label,
            module_address,
            module_identity_label,
            module_identity,
            module_choose_identity,
            module_install,
            module_busy: false,
            modules: Vec::new(),
            modules_loaded: false,
            modules_loading: false,
            folder_label,
            folder_value,
            change,
            refresh,
            package_label,
            select_all,
            clear,
            list_border,
            header_band,
            column_labels,
            list,
            row_group,
            empty_title,
            empty_detail,
            footer_rule,
            handset_surface,
            handset_picture,
            address_label,
            address,
            find_handset,
            handset_info,
            summary,
            install,
            status,
            progress_track,
            progress_fill,
            progress: None,
            folder: PathBuf::new(),
            catalog: None,
            rows: Vec::new(),
            batch: Vec::new(),
            busy: false,
            finding: false,
            startup_discovery_pending: true,
            detected_address: None,
            sender,
        }
    }

    fn layout(&mut self) {
        let height = self.window.h();
        let width = self.window.w() - MARGIN * 2;
        let right = MARGIN + width;
        self.brand.resize(MARGIN, 17, 43, 43);
        self.title.resize(MARGIN + 53, 21, width - 53, 36);
        self.tabs.resize(MARGIN, 70, width, height - 90);
        self.bar_panel.resize(MARGIN, 101, width, height - 121);
        self.module_panel.resize(MARGIN, 101, width, height - 121);
        self.module_refresh.resize(right - 166, 119, 166, 35);
        self.module_heading.resize(MARGIN, 119, width - 190, 35);
        self.module_list
            .resize(MARGIN, 168, width * 45 / 100, height - 320);
        self.layout_module_rows();
        self.module_details.resize(
            MARGIN + width * 45 / 100 + 18,
            168,
            width * 55 / 100 - 18,
            height - 320,
        );
        self.module_address_label
            .resize(MARGIN, height - 141, 170, 20);
        self.module_address.resize(MARGIN, height - 119, 170, 35);
        self.module_identity_label
            .resize(MARGIN + 180, height - 141, width - 180, 20);
        self.module_identity
            .resize(MARGIN + 180, height - 119, width - 180 - 286, 35);
        self.module_choose_identity
            .resize(right - 276, height - 119, 120, 35);
        self.module_install
            .resize(right - 146, height - 119, 146, 35);
        self.module_status.resize(MARGIN, height - 38, width, 22);
        self.folder_label.resize(MARGIN, 112, width, 19);
        let refresh_width = secondary_width(&self.refresh);
        let change_width = secondary_width(&self.change);
        let change_left = right - refresh_width - CONTROL_GAP - change_width;
        self.folder_value
            .resize(MARGIN, 136, change_left - CONTROL_GAP - MARGIN, 37);
        self.change.resize(change_left, 136, change_width, 37);
        self.refresh
            .resize(right - refresh_width, 136, refresh_width, 37);
        let clear_width = secondary_width(&self.clear);
        let select_width = secondary_width(&self.select_all);
        let select_left = right - clear_width - CONTROL_GAP - select_width;
        self.package_label.resize(MARGIN, 193, width, 34);
        self.select_all.resize(select_left, 193, select_width, 34);
        self.clear.resize(right - clear_width, 193, clear_width, 34);

        let header_y = 236;
        let list_y = header_y + 36;
        let list_bottom = height - 172;
        let columns = columns(width - SCROLLBAR - 2);
        self.list_border
            .resize(MARGIN, header_y, width, list_bottom - header_y);
        self.header_band
            .resize(MARGIN + 1, header_y + 1, width - 2, 34);
        for (index, label) in self.column_labels.iter_mut().enumerate() {
            let left = columns[index];
            let right = columns.get(index + 1).copied().unwrap_or(width);
            label.resize(MARGIN + 1 + left, header_y + 1, right - left - 12, 34);
        }
        self.list
            .resize(MARGIN + 1, list_y, width - 2, list_bottom - list_y - 1);
        let center = (list_y + list_bottom) / 2;
        self.empty_title
            .resize(MARGIN + 20, center - 31, width - 40, 24);
        self.empty_detail
            .resize(MARGIN + 20, center - 2, width - 40, 42);
        self.layout_rows();

        let handset_top = height - 156;
        let details = MARGIN + 104;
        self.footer_rule.resize(MARGIN, handset_top, width, 1);
        self.handset_surface
            .resize(MARGIN, handset_top + 1, width, 104);
        self.handset_picture
            .resize(MARGIN + 12, handset_top + 6, 76, 94);
        self.address_label
            .resize(details, handset_top + 39, 154, 16);
        self.handset_info
            .resize(details, handset_top + 12, width - 122, 21);
        self.address.resize(details, handset_top + 60, 152, 34);
        let find_width = secondary_width(&self.find_handset);
        self.find_handset.resize(
            details + 152 + CONTROL_GAP,
            handset_top + 60,
            find_width,
            34,
        );
        self.summary.resize(right - 268, handset_top + 60, 84, 34);
        self.install.resize(right - 174, handset_top + 59, 162, 36);
        self.status.resize(MARGIN, height - 45, width, 20);
        self.layout_progress();
        self.window.redraw();
    }

    fn layout_progress(&mut self) {
        let width = self.window.w() - MARGIN * 2;
        let top = self.window.h() - 19;
        if let Some(percent) = self.progress {
            self.progress_track.resize(MARGIN, top, width, 6);
            self.progress_track.show();
            if percent == 0 {
                self.progress_fill.hide();
            } else {
                self.progress_fill
                    .resize(MARGIN, top, width * i32::from(percent) / 100, 6);
                self.progress_fill.show();
            }
        } else {
            self.progress_track.hide();
            self.progress_fill.hide();
        }
        self.window.redraw();
    }

    fn set_progress(&mut self, percent: Option<u8>) {
        self.progress = percent;
        self.layout_progress();
    }

    fn layout_rows(&mut self) {
        let x = self.list.x();
        let y = self.list.y() - self.list.yposition();
        let width = self.list.w() - SCROLLBAR;
        self.row_group
            .resize(x, y, width, self.rows.len() as i32 * ROW_HEIGHT);
        let columns = columns(width);
        for (index, row) in self.rows.iter_mut().enumerate() {
            row.layout(x, y + index as i32 * ROW_HEIGHT, width, columns);
        }
        self.list.redraw();
    }

    fn layout_module_rows(&mut self) {
        let x = self.module_list.x() + 1;
        let y = self.module_list.y() - self.module_list.yposition();
        let width = self.module_list.w() - SCROLLBAR - 2;
        self.module_row_group.resize(
            x,
            y,
            width,
            self.module_rows.len() as i32 * MODULE_ROW_HEIGHT,
        );
        for (index, row) in self.module_rows.iter_mut().enumerate() {
            row.layout(x, y + index as i32 * MODULE_ROW_HEIGHT, width);
        }
        self.module_list.redraw();
    }

    fn refresh_controls(&mut self) {
        let count = self.rows.iter().filter(|row| row.selected()).count();
        let available = self.rows.iter().filter(|row| row.check.is_some()).count();
        self.summary.set_label(&format!("{count} selected"));
        enabled(&mut self.address, !self.busy);
        enabled(&mut self.change, !self.busy && !self.finding);
        enabled(&mut self.refresh, !self.busy && !self.finding);
        enabled(&mut self.find_handset, !self.busy && !self.finding);
        enabled(&mut self.select_all, !self.busy && count < available);
        enabled(&mut self.clear, !self.busy && count != 0);
        let can_install =
            !self.busy && !self.finding && count != 0 && !self.address.value().trim().is_empty();
        enabled(&mut self.install, can_install);
        self.install
            .set_color(if can_install { ACCENT } else { BORDER });
        self.install
            .set_label_color(if can_install { WHITE } else { MUTED });
        for row in &mut self.rows {
            if let Some(check) = &mut row.check {
                enabled(check, !self.busy);
            }
        }
    }

    fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
        self.refresh_controls();
    }

    fn set_status(&mut self, message: &str) {
        let message = display(message);
        self.status.set_label(&message);
        self.status.set_tooltip(&message);
    }

    fn set_handset_info(&mut self, message: &str) {
        let message = display(message);
        self.handset_info.set_label(&message);
        self.handset_info.set_tooltip(&message);
    }

    fn address_changed(&mut self) {
        let value = self.address.value();
        if self.detected_address.as_deref() != Some(value.trim()) {
            self.detected_address = None;
            set_handset_picture(&mut self.handset_picture, "");
            if !self.finding {
                self.set_handset_info(if value.trim().is_empty() {
                    "Connect a BlackBerry 10 handset"
                } else {
                    "Manual address"
                });
            }
        }
        self.refresh_controls();
    }

    fn maybe_start_discovery(&mut self) {
        if self.startup_discovery_pending && self.window.shown() && !self.busy {
            self.startup_discovery_pending = false;
            if self.address.value().trim().is_empty() {
                self.discover_handsets();
            }
        }
    }

    fn discover_handsets(&mut self) {
        if self.busy || self.finding {
            return;
        }
        self.finding = true;
        set_handset_picture(&mut self.handset_picture, "");
        self.set_handset_info("Looking for USB handsets…");
        self.refresh_controls();
        let previous_address = self.address.value();
        let sender = self.sender;
        if thread::Builder::new()
            .spawn(move || {
                sender.send(Message::HandsetsFound {
                    previous_address,
                    result: device::discover(),
                });
            })
            .is_err()
        {
            self.finding = false;
            self.set_handset_info("Could not start discovery. Enter the handset’s address.");
            self.refresh_controls();
        }
    }

    fn handsets_found(&mut self, previous_address: &str, result: Result<Vec<Handset>, String>) {
        self.finding = false;
        if self.address.value() != previous_address {
            self.set_handset_info("Manual address");
            self.refresh_controls();
            return;
        }
        match result {
            Ok(handsets) if handsets.is_empty() => {
                self.detected_address = None;
                self.set_handset_info("No USB handset found · Check USB data connection");
                self.handset_info.set_tooltip("Unlock the handset, enable its USB network connection, and try Find handset again. You can also enter its USB IPv4 address manually.");
            }
            Ok(mut handsets) => {
                let handset = if handsets.len() == 1 {
                    handsets.pop()
                } else {
                    choose_handset(&handsets).and_then(|index| handsets.into_iter().nth(index))
                };
                if let Some(handset) = handset {
                    let address = handset.address.to_string();
                    self.address.set_value(&address);
                    self.detected_address = Some(address);
                    self.set_handset_info(&handset_name(&handset));
                    set_handset_picture(&mut self.handset_picture, &handset.model);
                } else {
                    self.set_handset_info("USB handsets found. Select Find handset to choose one.");
                }
            }
            Err(error) => {
                self.detected_address = None;
                self.set_handset_info("USB discovery unavailable. Enter the handset’s address.");
                self.handset_info.set_tooltip(&display(&error));
            }
        }
        self.refresh_controls();
    }

    fn show_empty(&mut self, heading: &str, detail: &str) {
        self.empty_title.set_label(heading);
        self.empty_detail.set_label(detail);
        self.empty_detail.set_tooltip(detail);
        self.empty_title.show();
        self.empty_detail.show();
        self.window.redraw();
    }

    fn start_worker(
        &mut self,
        message: &str,
        work: impl FnOnce(app::Sender<Message>) + Send + 'static,
    ) -> bool {
        self.set_progress(None);
        self.set_status(message);
        self.set_busy(true);
        let sender = self.sender;
        if thread::Builder::new().spawn(move || work(sender)).is_err() {
            self.set_status("Could not start the background operation. Try again.");
            self.set_busy(false);
            return false;
        }
        true
    }

    fn choose_folder(&mut self) {
        let mut chooser = FileDialog::new(FileDialogType::BrowseFile);
        chooser.set_title("Choose application BAR file");
        chooser.set_filter("BAR files\t*.bar");
        if let Some(parent) = self.folder.parent().filter(|parent| parent.is_dir()) {
            let _ = chooser.set_directory(&parent.to_path_buf());
        }
        match chooser.try_show() {
            Ok(FileDialogAction::Success) => {
                let file = chooser.filename();
                if !file.as_os_str().is_empty() {
                    self.folder = file;
                    self.scan_folder();
                }
            }
            Ok(FileDialogAction::Cancelled) => {}
            Err(error) => self.set_status(&format!("Could not open the folder picker. {error}")),
        }
    }

    fn scan_folder(&mut self) {
        let file = self.folder.clone();
        if file.as_os_str().is_empty() {
            self.show_empty(
                "Choose a BAR file",
                "Select an application BAR to install on the handset.",
            );
            return;
        }
        let displayed = display(&file.to_string_lossy());
        self.folder_value.set_label(&format!("  {displayed}"));
        self.folder_value.set_tooltip(&displayed);
        self.batch.clear();
        self.list.scroll_to(0, 0);
        self.row_group.clear();
        self.rows.clear();
        self.layout_rows();
        self.package_label.set_label("Selected BAR");
        self.show_empty(
            "Checking BAR file…",
            "Validating the selected application BAR.",
        );
        if !self.start_worker("Checking BAR file…", move |sender| {
            sender.send(Message::Scanned(catalog::single_bar(&file)));
        }) {
            self.show_empty("Could not check this BAR", "Use Recheck to try again.");
        }
    }

    fn folder_scanned(&mut self, result: Result<Catalog, String>) {
        self.catalog = match result {
            Ok(catalog) => Some(catalog),
            Err(error) => {
                self.show_empty("BAR file unavailable", &display(&error));
                self.set_status("Choose another BAR file or use Recheck.");
                self.set_busy(false);
                self.maybe_start_discovery();
                return;
            }
        };
        let catalog = self
            .catalog
            .as_ref()
            .expect("successful scan supplied a catalog");
        let count = catalog.items.len();
        let available = catalog
            .items
            .iter()
            .filter(|item| item.package.is_some())
            .count();
        let warnings = catalog.warnings.clone();
        self.package_label.set_label("Selected BAR");
        if count == 0 {
            self.show_empty("No BAR selected", "Choose an application BAR file.");
        } else {
            self.empty_title.hide();
            self.empty_detail.hide();
            self.row_group.begin();
            self.rows = catalog
                .items
                .iter()
                .enumerate()
                .map(|(index, item)| Row::new(index, item, self.sender))
                .collect();
            if let Some(row) = self.rows.first_mut() {
                row.set_selected(true);
                if let Some(check) = &mut row.check {
                    check.hide();
                }
            }
            self.row_group.end();
        }
        self.layout_rows();
        if let Some(warning) = warnings.first() {
            let additional = warnings.len() - 1;
            let suffix = if additional == 0 {
                String::new()
            } else {
                format!(" · {additional} more")
            };
            self.set_status(&format!("{warning}{suffix}"));
            self.status.set_tooltip(
                &warnings
                    .iter()
                    .map(|message| display(message))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        } else if count > 0 && available == 0 {
            self.set_status("This BAR cannot be installed. Review the Result column.");
        } else if count > 0 {
            self.set_status("Enter or find the handset’s USB address, then install the BAR.");
        } else {
            self.set_status("");
        }
        self.set_busy(false);
        self.maybe_start_discovery();
    }

    fn begin_install(&mut self) {
        self.batch = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(index, row)| row.selected().then_some(index))
            .collect();
        let address = self.address.value();
        let Some(catalog) = &self.catalog else { return };
        if self.batch.is_empty() || address.trim().is_empty() {
            return;
        }
        let ids = self
            .batch
            .iter()
            .filter_map(|&index| {
                catalog.items[index]
                    .package
                    .as_ref()
                    .map(|package| &package.package_id)
            })
            .collect::<HashSet<_>>();
        if ids.len() != self.batch.len() {
            self.set_status("Select only one BAR for each package ID.");
            return;
        }
        self.start_worker("Checking handset connection…", move |sender| {
            sender.send(Message::HandsetChecked(device::probe(&address)));
        });
    }

    fn handset_checked(&mut self, result: Result<Handset, String>) {
        let handset = match result {
            Ok(handset) => handset,
            Err(error) => {
                self.set_status(&error);
                self.set_busy(false);
                return;
            }
        };
        self.set_handset_info(&handset_name(&handset));
        set_handset_picture(&mut self.handset_picture, &handset.model);
        let Some(catalog) = &self.catalog else {
            self.set_busy(false);
            return;
        };
        let packages = self
            .batch
            .iter()
            .filter_map(|&index| catalog.items[index].package.clone())
            .collect::<Vec<_>>();
        let pin: Vec<_> = handset
            .fingerprint
            .as_bytes()
            .chunks(8)
            .map(|part| String::from_utf8_lossy(part).to_ascii_uppercase())
            .collect();
        let pin = pin
            .chunks(4)
            .map(|row| row.join(" "))
            .collect::<Vec<_>>()
            .join("\n");
        let count = packages.len();
        let mut listing = packages
            .iter()
            .take(6)
            .map(|package| format!("• {} {}", display(&package.name), display(&package.version)))
            .collect::<Vec<_>>()
            .join("\n");
        if count > 6 {
            listing.push_str(&format!("\n…and {} more", count - 6));
        }
        dialog::message_title("Confirm handset and packages");
        let selection = dialog::choice2_default(
            &format!(
                "{} {} · {}\n\nSHA-256 certificate fingerprint\n{pin}\n\n\
                 Confirm the address belongs to your directly connected handset.\n\
                 Compare the fingerprint with a known copy if available.\n\n\
                 Install {count} selected package(s)?\n{listing}",
                display(&handset.model),
                display(&handset.version),
                handset.address,
            ),
            "Cancel",
            "Install updates",
            "Reinstall same version",
        );
        if !matches!(selection, Some(1 | 2)) {
            self.set_status("Installation canceled.");
            self.set_busy(false);
            return;
        }
        let reinstall_same_version = selection == Some(2);
        if self.start_worker("Preparing selected packages…", move |sender| {
            let ask_password = || {
                let (reply, password) = std::sync::mpsc::channel();
                sender.send(Message::PasswordNeeded(reply));
                password.recv().ok().flatten()
            };
            let _ = device::install(
                handset,
                ask_password,
                &packages,
                reinstall_same_version,
                |index, status| sender.send(Message::Progress(index, status)),
            );
            sender.send(Message::Finished);
        }) {
            for &index in &self.batch {
                self.rows[index].set_result("Queued");
            }
        }
    }

    fn focus_row(&mut self, index: usize) {
        let top = index as i32 * ROW_HEIGHT;
        let position = self.list.yposition();
        let next = if top < position {
            top
        } else if top + ROW_HEIGHT > position + self.list.h() {
            top + ROW_HEIGHT - self.list.h()
        } else {
            return;
        };
        self.list.scroll_to(0, next);
    }

    fn install_progress(&mut self, index: Option<usize>, event: InstallEvent) {
        match (index, event) {
            (None, InstallEvent::Message(status)) => {
                self.set_progress(None);
                self.set_status(&status);
            }
            (Some(index), event) => {
                let Some(&row) = self.batch.get(index) else {
                    return;
                };
                let count = self.batch.len();
                let name = self
                    .catalog
                    .as_ref()
                    .map(|catalog| catalog.items[row].name.as_str())
                    .unwrap_or_default();
                let (phase, percent) = match event {
                    InstallEvent::Message(status) => {
                        let footer = match status.as_str() {
                            "Device accepted" if index + 1 == count => {
                                format!("Finalizing install · {count} of {count} accepted")
                            }
                            _ => format!("{status} · {} of {count} · {name}", index + 1),
                        };
                        self.rows[row].set_result(&status);
                        self.set_status(&footer);
                        self.set_progress(None);
                        return;
                    }
                    InstallEvent::Uploading(percent) => ("Uploading", percent),
                    InstallEvent::Installing(percent) => ("Installing", percent),
                };
                let status = format!("{phase} {} of {count} · {name} · {percent}%", index + 1);
                self.rows[row].set_result(&format!("{phase} · {percent}%"));
                self.set_status(&status);
                self.set_progress(Some(percent));
            }
            _ => {}
        }
    }

    fn handle(&mut self, message: Message) {
        match message {
            Message::TabChanged => self.tab_changed(),
            Message::RefreshModules => self.refresh_modules(),
            Message::ModulesLoaded(result) => self.modules_loaded(result),
            Message::ModuleSelected(index) => self.module_selected(index),
            Message::ChooseIdentity => self.choose_identity(),
            Message::InstallModule if !self.module_busy => self.begin_module_install(),
            Message::ModuleProgress(status) => self.module_status.set_label(&display(&status)),
            Message::ModuleFinished(result) => {
                self.module_busy = false;
                enabled(&mut self.module_refresh, true);
                if let Some(index) = self.selected_module {
                    self.module_selected(index);
                }
                self.module_status.set_label(&match result {
                    Ok(()) => "AutoRoot installer completed. Check the module's activation on the handset.".into(),
                    Err(error) => display(&error),
                });
            }
            Message::ChangeFolder if !self.busy && !self.finding => self.choose_folder(),
            Message::Refresh if !self.busy && !self.finding => self.scan_folder(),
            Message::Install if !self.busy && !self.finding => self.begin_install(),
            Message::FindHandset => self.discover_handsets(),
            Message::HandsetsFound {
                previous_address,
                result,
            } => {
                self.handsets_found(&previous_address, result);
            }
            Message::SelectAll | Message::ClearSelection if !self.busy => {
                let selected = matches!(message, Message::SelectAll);
                for row in &mut self.rows {
                    row.set_selected(selected);
                }
                self.list.redraw();
                self.refresh_controls();
            }
            Message::SelectionChanged(index) => {
                if let Some(row) = self.rows.get_mut(index) {
                    row.paint_selection();
                    self.list.redraw();
                }
                self.refresh_controls();
            }
            Message::FocusRow(index) if index < self.rows.len() => self.focus_row(index),
            Message::AddressChanged => self.address_changed(),
            Message::Layout => self.layout(),
            Message::Scanned(result) => self.folder_scanned(result),
            Message::HandsetChecked(result) => self.handset_checked(result),
            Message::PasswordNeeded(reply) => {
                dialog::message_title("Handset password");
                let _ = reply.send(dialog::password_default("Enter the handset password.", ""));
            }
            Message::Progress(index, event) => self.install_progress(index, event),
            Message::Finished => {
                self.set_progress(None);
                self.set_busy(false);
            }
            Message::Close if self.module_busy => self
                .module_status
                .set_label("Wait for the module installation to finish."),
            Message::Close if self.busy => {
                self.set_status("Wait for the current operation to finish.")
            }
            Message::Close => self.window.hide(),
            _ => {}
        }
    }
}

fn columns(width: i32) -> [i32; 4] {
    let remaining = width - 94 - 174;
    let version = remaining * 57 / 100;
    [PACKAGE_NAME_X, version, version + 94, width - 174]
}

fn enabled(widget: &mut impl WidgetExt, active: bool) {
    if active {
        widget.activate();
    } else {
        widget.deactivate();
    }
}

fn text(value: &str, size: i32, color: Color, font: Font) -> Frame {
    let mut frame = Frame::default();
    frame.set_label(value);
    frame.set_align(Align::Inside | Align::Left | Align::Clip);
    frame.set_label_size(size);
    frame.set_label_color(color);
    frame.set_label_font(font);
    frame
}

fn cell(value: &str) -> Frame {
    let value = display(value);
    let mut label = text(&value, 14, MUTED, Font::Helvetica);
    label.set_tooltip(&value);
    label
}

fn fill(color: Color) -> Frame {
    let mut frame = Frame::default();
    frame.set_frame(FrameType::FlatBox);
    frame.set_color(color);
    frame
}

fn image_mark(mut image: impl ImageExt + 'static, size: i32) -> Frame {
    image.scale(size, size, true, true);
    let mut frame = Frame::default();
    frame.draw(move |frame| {
        let (width, height) = (image.w(), image.h());
        image.draw(
            frame.x() + (frame.w() - width) / 2,
            frame.y() + (frame.h() - height) / 2,
            width,
            height,
        );
    });
    frame
}

fn brand_mark(size: i32) -> Frame {
    PngImage::from_data(BRAND_PNG)
        .map(|image| image_mark(image, size))
        .unwrap_or_default()
}

fn package_mark(item: &CatalogItem) -> Frame {
    if let Some(icon) = &item.icon
        && let Ok(image) = RgbImage::new(&icon.rgba, icon.width, icon.height, ColorDepth::Rgba8)
    {
        return image_mark(image, PACKAGE_MARK);
    }
    let mut frame = Frame::default();
    frame.draw(|frame| {
        let x = frame.x() + (frame.w() - 18) / 2;
        let y = frame.y() + (frame.h() - 18) / 2;
        draw::set_draw_color(MUTED);
        draw::draw_rect(x, y + 3, 18, 14);
        draw::draw_line(x, y + 3, x + 3, y);
        draw::draw_line(x + 3, y, x + 14, y);
        draw::draw_line(x + 14, y, x + 17, y + 3);
        draw::draw_line(x + 7, y + 7, x + 10, y + 7);
    });
    frame
}

fn handset_art(model: &str) -> Option<(&'static str, &'static [u8])> {
    let model = model.trim().to_ascii_uppercase();
    let family = model.strip_prefix("BLACKBERRY ").unwrap_or(&model);
    let code = family
        .split(|ch: char| ch.is_ascii_digit() || ch == '-')
        .next()?;
    Some(match (family, code) {
        ("SQW100-3" | "PASSPORT AT&T", _) => (
            "BlackBerry Passport AT&T",
            include_bytes!("../assets/handsets/passport-att.png"),
        ),
        ("SQW100-4" | "PASSPORT SILVER EDITION", _) => (
            "BlackBerry Passport Silver Edition",
            include_bytes!("../assets/handsets/passport-silver.png"),
        ),
        ("Q10", _) | (_, "SQN") => (
            "BlackBerry Q10",
            include_bytes!("../assets/handsets/q10.png"),
        ),
        ("Q5", _) | (_, "SQR") => ("BlackBerry Q5", include_bytes!("../assets/handsets/q5.png")),
        ("CLASSIC" | "Q20", _) | (_, "SQC") => (
            "BlackBerry Classic",
            include_bytes!("../assets/handsets/classic.png"),
        ),
        ("PASSPORT", _) | (_, "SQW") => (
            "BlackBerry Passport",
            include_bytes!("../assets/handsets/passport.png"),
        ),
        ("Z10", _) | (_, "STL") => (
            "BlackBerry Z10",
            include_bytes!("../assets/handsets/z10.png"),
        ),
        ("Z30", _) | (_, "STA") => (
            "BlackBerry Z30",
            include_bytes!("../assets/handsets/z30.png"),
        ),
        ("LEAP", _) | (_, "STR") => (
            "BlackBerry Leap",
            include_bytes!("../assets/handsets/leap.png"),
        ),
        ("Z3", _) | (_, "STJ") => ("BlackBerry Z3", include_bytes!("../assets/handsets/z3.png")),
        ("P'9982" | "P9982" | "PORSCHE DESIGN P'9982", _) | (_, "STK") => (
            "BlackBerry P’9982",
            include_bytes!("../assets/handsets/p9982.png"),
        ),
        ("P'9983" | "P9983" | "PORSCHE DESIGN P'9983", _) | (_, "SQK") => (
            "BlackBerry P’9983",
            include_bytes!("../assets/handsets/p9983.png"),
        ),
        _ => return None,
    })
}

fn set_handset_picture(frame: &mut Frame, model: &str) {
    let (label, bytes) = handset_art(model).unwrap_or((
        "Generic BlackBerry 10 handset",
        include_bytes!("../assets/handsets/generic.png"),
    ));
    let image = PngImage::from_data(bytes).ok().map(|mut image| {
        image.scale(76, 92, true, true);
        image
    });
    frame.set_image(image);
    frame.set_tooltip(label);
    frame.redraw();
}

fn handset_name(handset: &Handset) -> String {
    let model = match handset_art(&handset.model) {
        Some((label, _)) if !label.eq_ignore_ascii_case(&handset.model) => {
            format!("{label} ({})", handset.model)
        }
        Some((label, _)) => label.into(),
        None if handset.model.is_empty() => "BlackBerry 10 handset".into(),
        None => handset.model.clone(),
    };
    if handset.version.is_empty() {
        display(&model)
    } else {
        display(&format!("{model} · OS {}", handset.version))
    }
}

fn choose_handset(handsets: &[Handset]) -> Option<usize> {
    let mut chooser = Window::new(0, 0, 500, 301, "Choose USB handset").center_screen();
    chooser.set_color(SHELL);
    chooser.set_icon(PngImage::from_data(BRAND_PNG).ok());
    let mut title = text("Choose USB handset", 20, INK, Font::HelveticaBold);
    title.resize(24, 21, 452, 30);
    let mut list = HoldBrowser::new(24, 63, 452, 153, None);
    list.set_format_char('\0');
    list.set_text_size(15);
    for handset in handsets {
        list.add(&format!("{} · {}", handset_name(handset), handset.address));
    }
    let mut cancel = Button::new(269, 241, 88, 36, "Cancel");
    let mut use_handset = Button::new(369, 241, 107, 36, "Use handset");
    use_handset.set_color(ACCENT);
    use_handset.set_label_color(WHITE);
    use_handset.set_down_frame(FrameType::UpBox);
    use_handset.deactivate();
    let mut use_button = use_handset.clone();
    list.set_callback(move |list| enabled(&mut use_button, list.value() > 0));

    let result = Rc::new(Cell::new(None));
    let selected = Rc::clone(&result);
    let mut use_window = chooser.clone();
    use_handset.set_callback(move |_| {
        if list.value() > 0 {
            selected.set(Some((list.value() - 1) as usize));
            use_window.hide();
        }
    });
    let mut cancel_window = chooser.clone();
    cancel.set_callback(move |_| cancel_window.hide());
    chooser.end();
    chooser.make_modal(true);
    chooser.show();
    while chooser.shown() && app::wait() {}
    app::delete_widget(chooser);
    result.get()
}

fn action(
    label: &str,
    icon: &[u8],
    primary: bool,
    sender: app::Sender<Message>,
    message: fn() -> Message,
) -> Button {
    let mut button = Button::default();
    let (base, hover, ink) = if primary {
        (ACCENT, ACCENT_HOVER, WHITE)
    } else {
        (WHITE, HOVER, INK)
    };
    let gap = if primary { "  " } else { " " };
    button.set_label(&format!("{gap}{label}"));
    button.set_image(PngImage::from_data(icon).ok());
    button.set_align(Align::Inside | Align::Center | Align::ImageNextToText);
    button.set_label_font(Font::HelveticaBold);
    button.set_label_size(13);
    button.set_label_color(ink);
    button.set_color(base);
    button.set_selection_color(hover);
    button.set_down_frame(FrameType::UpBox);
    button.set_callback(move |_| sender.send(message()));
    button.handle(move |button, event| {
        match event {
            Event::Enter if button.active() => button.set_color(hover),
            Event::Leave if button.active() => button.set_color(base),
            _ => return false,
        }
        button.redraw();
        false
    });
    button
}

fn secondary_width(button: &Button) -> i32 {
    draw::set_font(button.label_font(), button.label_size());
    let (label_width, _) = draw::measure(&button.label(), false);
    label_width + CONTROL_ICON + 2 * CONTROL_PADDING
}

fn button_frame(x: i32, y: i32, width: i32, height: i32, color: Color) {
    let border = if color == ACCENT || color == ACCENT_HOVER {
        color
    } else {
        BORDER
    };
    draw::set_draw_color(color);
    draw::draw_rounded_rectf(x, y, width, height, 5);
    draw::set_draw_color(border);
    draw::draw_rounded_rect(x, y, width, height, 5);
}

fn field_frame(x: i32, y: i32, width: i32, height: i32, color: Color) {
    draw::draw_rect_fill(x, y, width, height, color);
    draw::draw_rect_with_color(x, y, width, height, FIELD_BORDER);
}

fn focus_frame(_: FrameType, x: i32, y: i32, width: i32, height: i32, _: Color, background: Color) {
    let color = if background == ACCENT || background == ACCENT_HOVER {
        WHITE
    } else {
        ACCENT
    };
    draw::draw_rect_with_color(x + 2, y + 2, width - 4, height - 4, color);
}

fn display(value: &str) -> String {
    value
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

fn splash_screen() -> Window {
    let mut splash = Window::new(0, 0, 450, 148, APP_TITLE).center_screen();
    splash.set_border(false);
    splash.set_color(SHELL);
    splash.set_icon(PngImage::from_data(BRAND_PNG).ok());
    let mut panel = fill(WHITE);
    panel.resize(1, 1, 448, 146);
    let mut logo = brand_mark(62);
    logo.resize(26, 43, 62, 62);
    let mut title = text(APP_TITLE, 23, INK, Font::HelveticaBold);
    title.resize(106, 43, 318, 35);
    let mut activity = text("Loading packages…", 14, MUTED, Font::Helvetica);
    activity.resize(106, 83, 318, 23);
    splash.end();
    splash
}

fn main() {
    let app = app::App::default().with_scheme(app::Scheme::Base);
    app::background(246, 247, 250);
    app::background2(255, 255, 255);
    app::foreground(27, 34, 51);
    app::set_frame_type_with_focus_cb(FrameType::UpBox, button_frame, 2, 2, 4, 4, focus_frame);
    app::set_frame_type_with_focus_cb(FrameType::DownBox, field_frame, 2, 2, 4, 4, focus_frame);
    let (sender, receiver) = app::channel();
    let mut ui = Ui::new(sender);
    let mut splash = splash_screen();
    ui.layout();
    ui.refresh_controls();
    splash.show();
    ui.show_empty(
        "Choose a BAR file",
        "Select an application BAR to install on the handset.",
    );
    ui.refresh_modules();
    app::add_timeout3(0.42, move |_| sender.send(Message::Reveal));
    while app.wait() {
        while let Some(message) = receiver.recv() {
            if matches!(message, Message::Reveal) {
                ui.window.show();
                splash.hide();
                ui.maybe_start_discovery();
            } else {
                ui.handle(message);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::handset_art;

    #[test]
    fn resolves_handset_family_codes_and_marketing_names() {
        assert_eq!(handset_art("SQN100-3").unwrap().0, "BlackBerry Q10");
        assert_eq!(
            handset_art("BlackBerry Q20").unwrap().0,
            "BlackBerry Classic"
        );
        assert_eq!(handset_art("SQW100-1").unwrap().0, "BlackBerry Passport");
        assert_eq!(
            handset_art("SQW100-3").unwrap().0,
            "BlackBerry Passport AT&T"
        );
        assert_eq!(
            handset_art("SQW100-4").unwrap().0,
            "BlackBerry Passport Silver Edition"
        );
        assert_ne!(handset_art("Q10").unwrap().1, handset_art("Q20").unwrap().1);
        assert!(handset_art("BB10 handset").is_none());
    }
}
