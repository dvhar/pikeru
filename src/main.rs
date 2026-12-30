use unicode_segmentation::UnicodeSegmentation;
use std::fmt;
use resvg;
use tiny_skia;
use iced_gif;
use iced_gif::widget::gif;
use img::load_from_memory;
use img;
use img::metadata::Orientation;
use std::io::Cursor;
use webp;
use num_cpus;
use itertools::Itertools;
mod wrapper;
mod iced_drop;
mod mouse;
use mouse::mouse_area;
mod style;
mod theme;
#[cfg(test)]
mod picker_tests;
use iced::{
    advanced::widget::Id,
    Rectangle, Padding,
    alignment, executor, subscription,
    Application, Command, Length, Element,
    mouse::Event::{ButtonPressed, WheelScrolled},
    mouse::Button::{Back,Forward},
    mouse::ScrollDelta,
    keyboard::Event::{KeyPressed,KeyReleased},
    keyboard::Key,
    keyboard::key::Named::{Shift,Control,ArrowUp,ArrowDown,ArrowLeft,ArrowRight,Enter,Backspace,PageUp,PageDown,Space,Tab,Delete},
    keyboard::key::Named,
    widget::{
        horizontal_space, vertical_space, slider,
        container::Id as CId,
        image, image::Handle, Column, Row, text, responsive,
        Scrollable, scrollable, scrollable::{Direction,Properties},
        Button, TextInput, Text, Checkbox,
        column, row, container,
        svg, text_input,
        rule::Rule,
    },
    futures::{
        sink::SinkExt,
        StreamExt,
    },
    event::{self, Status, Event::{Mouse,Keyboard}},
    Point, Size,
};
use tokio::{
    fs::File, io::AsyncReadExt,
    sync::mpsc::{
        UnboundedReceiver as UReceiver,
        UnboundedSender as USender,
        unbounded_channel,
    }
};
use std::{
    ops::{Deref,DerefMut},
    collections::{HashMap,HashSet},
    fs, str, mem,
    path::{PathBuf,Path},
    process::{self, Command as OsCmd},
    sync::Arc,
    time::{Instant,Duration},
    cell::RefCell,
};
use video_rs::{Decoder, Location, DecoderBuilder, Resize};
use ndarray;
use mime_guess;
use getopts::Options;
use inotify::{Inotify, WatchMask, WatchDescriptor, EventMask};
use iced_aw::{
    menu_bar,
    menu::{Item, Menu},
    modal, Card,
    ContextMenu,
    Spinner,
};
use md5::{Md5,Digest};
use fuzzy_matcher::{self, FuzzyMatcher};
use zbus::{Result,proxy,Connection,blocking};
use ignore::{gitignore,Match};
use chrono::{DateTime,Utc};

const ROW_HEIGHT: f32 = 25.0;

macro_rules! die {
    ($($arg:tt)*) => {{
        eprintln!($($arg)*);
        std::process::exit(1);
    }};
}

fn cli(flags: &getopts::Matches) {
    if flags.opt_present("c") {
        IndexProxy::clear_queue();
        std::process::exit(0);
    }
    if flags.opt_present("v") {
        println!("1.19");
        std::process::exit(0);
    }
    let cmd = if flags.opt_present("d") {
        include_str!("../xdg_portal/unsetconfig.sh")
    } else if flags.opt_present("e") {
        include_str!("../xdg_portal/setconfig.sh")
    } else { "" };
    if !cmd.is_empty() {
        let res = std::process::Command::new("bash").arg("-c").arg(cmd).output();
        match res {
            Ok(out) if out.status.success() => println!("{}", unsafe{std::str::from_utf8_unchecked(&out.stdout)}),
            Ok(out) => unsafe {die!("Error:{}\n{}",
                std::str::from_utf8_unchecked(&out.stdout),
                std::str::from_utf8_unchecked(&out.stderr))},
            Err(e) => die!("Command failed:{}", e),
        }
        std::process::exit(0);
    }
}

fn main() -> iced::Result {
    let mut conf = Config::new();
    conf.update(false);
    let resizeable = conf.resizeable_flag.unwrap_or(conf.resizeable.is_true());
    video_rs::init().unwrap();
    let id = mem::take(&mut conf.id);
    let mut settings = iced::Settings::with_flags(conf);
    settings.id = Some(id);
    settings.window.level = iced::window::Level::AlwaysOnTop;
    settings.window.position = iced::window::Position::Centered;
    settings.window.resizable = resizeable;
    FilePicker::run(settings)
}

#[derive(PartialEq)]
enum TriBool {
    True,
    False,
    OnlyNotPortal,
}

impl fmt::Display for TriBool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TriBool::True => write!(f, "true"),
            TriBool::False => write!(f, "false"),
            TriBool::OnlyNotPortal => write!(f, "sometimes"),
        }
    }
}
impl TriBool {
    fn is_true(&self) -> bool {
        if *self == TriBool::OnlyNotPortal {
            return !matches!(std::env::var("PK_XDG"), Ok(_))
        }
        *self == TriBool::True
    }
}

#[derive(PartialEq)]
enum DelConfirm {
    Always,
    Never,
    Key,
    Click,
}
impl DelConfirm {
    fn need_confirm(&self, by_key: bool) -> bool {
        match self {
            DelConfirm::Always => true,
            DelConfirm::Never => false,
            DelConfirm::Key => by_key,
            DelConfirm::Click => !by_key,
        }
    }
}
impl fmt::Display for DelConfirm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DelConfirm::Always => write!(f, "true"),
            DelConfirm::Never => write!(f, "false"),
            DelConfirm::Key => write!(f, "key"),
            DelConfirm::Click => write!(f, "click"),
        }
    }
}

struct Config {
    title: String,
    id: String,
    path: String,
    mode: Mode,
    sort_by: i32,
    bookmarks: Vec<Bookmark>,
    cmds: Vec<Cmd>,
    terminal: String,
    thumb_size: f32,
    dpi_scale: f64,
    window_size: Size,
    need_update: bool,
    gitignore: String,
    respect_gitignore: bool,
    icon_view: bool,
    home: String,
    resizeable: TriBool,
    resizeable_flag: Option::<bool>,
    keep_open: bool,
    forget_changes: bool,
    do_index: bool,
    show_hidden: bool,
    fuzzy_search: bool,
    recursive_search: bool,
    show_sidebar: bool,
    icon_theme: Option<String>,
    font_name: Option<String>,
    delete_confirmation: DelConfirm,
    auto_icon_threshold: Option<usize>,
    command_confirmation: bool,
    no_cache: bool,
}

impl Config {

    #[inline]
    fn saving(self: &Self) -> bool { self.mode == Mode::Save }
    #[inline]
    fn multi(self: &Self) -> bool { self.mode == Mode::Files }
    #[inline]
    fn dir(self: &Self) -> bool { self.mode == Mode::Dir }

    fn new() -> Self {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let mut opts = Options::new();
        let pwd = std::env::var("PWD").unwrap();
        opts.optopt("t", "title", "Title of the filepicker window", "NAME");
        opts.optopt("i", "id", "ID of the filepicker window (default 'pikeru')", "ID");
        opts.optopt("m", "mode", "Mode of file selection. Default is files", "[file, files, save, dir]");
        opts.optopt("p", "path", "Initial path", "PATH");
        opts.optopt("g", "geom", "window size", "WxH");
        opts.optflag("c", "clear", "Clear the semantic search indexer queue");
        opts.optflag("d", "disable", "Configure xdg portal to not use pikeru as your system filepicker");
        opts.optflag("e", "enable", "Configure xdg portal to use pikeru as your system filepicker");
        opts.optflag("u", "unresizeable", "Make window unresizable to avoid tiling it on tiling window managers");
        opts.optflag("r", "resizeable", "Make window resizable");
        opts.optflag("l", "list", "Start in list view mode");
        opts.optflag("n", "icon", "Start in icon view mode");
        opts.optflag("k", "keep", "Keep window open to select more files");
        opts.optflag("f", "forget", "Don't update the config with any changed settings");
        opts.optflag("x", "noindex", "Don't update the semantic search index with visited directories");
        opts.optflag("s", "noside", "No sidebar");
        opts.optopt("a", "auto-icon-threshold", "Auto-switch to icon view when visible images >= N (implies list mode; 0=always)", "N");
        opts.optflag("h", "help", "Show usage information");
        opts.optflag("v", "version", "Show pikeru version");
        opts.optflag("C", "no-cache", "Do not load or save thumbnails from the cache (rebuilds them every time)");
        let matches = match opts.parse(&args) {
            Ok(m) => m,
            Err(e) => die!("Bad args: {}", e),
        };
        if matches.opt_present("h") {
            let cando_pdf = std::process::Command::new("which").arg("pdftoppm").output().map_or(false, |output| output.status.success());
            let cando_epub = std::process::Command::new("which").arg("epub-thumbnailer").output().map_or(false, |output| output.status.success());
            let extra_thumbs = match (cando_pdf, cando_epub) {
                (true,true) => "",
                (true,false) => "To handle epub thumbnails, install epub-thumbnailer.",
                (false,true) => "To handle pdf thumbnails, install pdftoppm.",
                (false,false) => "To handle pdf and epub thumbnails, install pdftoppm and epub-thumbnailer.",
            };
            println!("{}\n{}\n{}\n{}",opts.usage("pikeru"),
                "Keybindings when an input box is not focused:
  h/j/k/l      Navigate left/down/up/right (vim-style)
  Arrow keys   Navigate (same as h/j/k/l)
  v            Toggle between icon and list view
  i            Focus the filepath input
  s or /       Focus the search bar
  n            Create new directory
  t            Open terminal in current directory
  y            Copy selected file(s)
  p            Paste from clipboard
  1            Sort by name (ascending)
  2            Sort by name (descending)
  3            Sort by age (oldest first)
  4            Sort by age (newest first)
  Delete       Delete selected file(s)
  Tab          Cycle through bookmarks (forward)
  Shift+Tab    Cycle through bookmarks (backward)
  Backspace    Go up one directory
  Enter        Open/enter selected item
  Space        Toggle image preview
  r            Rename selected file(s)
  q            Exit",
                "\nFile picker config file is ~/.config/pikeru.conf.\nThe portal config file which includes the semantic search indexer and postprocessor, is by default ~/.config/xdg-desktop-portal-pikeru/config.",
                extra_thumbs);
            std::process::exit(0);
        }

        let home = std::env::var("HOME").unwrap();
        let confpath = Path::new(&home).join(".config").join("pikeru.conf").to_string_lossy().to_string();
        let tpath = Path::new(&home).join(".cache").join("pikeru").join("thumbnails");
        let txt = std::fs::read_to_string(confpath).unwrap_or("".to_string());
        #[derive(PartialEq)]
        enum S { Commands, Settings, Bookmarks, Ignore }
        let mut section = S::Commands;
        let mut bookmarks = vec![];
        let mut cmds = vec![Cmd::builtin("Delete"),
                            Cmd::builtin("Rename"),
                            Cmd::builtin("Cut"),
                            Cmd::builtin("Copy"),
                            Cmd::builtin("Paste"),
                            Cmd::builtin("Terminal"),
                        ];
        let mut respect_gitignore = true;
        let mut icon_view = true;
        let mut gitignore = format!("{}\n{}/*\n", ".git/".to_string(), tpath.to_string_lossy());
        let mut sort_by = 1;
        let mut thumb_size = 160.0;
        let mut window_size: Size = Size { width: 1024.0, height: 768.0 };
        let mut dpi_scale: f32 = 1.0;
        let mut show_hidden = false;
        let mut fuzzy_search = true;
        let mut recursive_search = true;
        let mut delete_confirmation = DelConfirm::Key;
        let mut icon_theme: Option<String> = None;
        let mut font_name: Option<String> = None;
        let mut terminal = String::new();
        let mut auto_icon_threshold: Option<usize> = None;
        let mut command_confirmation: bool = false;
        let mut opts_missing = 15;
        let mut resizeable = match std::env::var("XDG_CURRENT_DESKTOP").unwrap_or("".to_string()).to_lowercase().as_str() {
            "i3"|"sway"|"dwm"|"dwl"|"hyprland"|"bspwm"|"awesome"|"xmonad"|"qtile"|"spectrwm"|"herbstluftwm"|"notion" => TriBool::OnlyNotPortal,
            _ => TriBool::True,
        };
        let mut resizeable_flag: Option::<bool> = None;
        for line in txt.lines().map(|s|s.trim()).filter(|s|s.len()>0 && !s.starts_with('#')) {
            match line {
                "[Commands]" => section = S::Commands,
                "[Settings]" => section = S::Settings,
                "[Bookmarks]" => section = S::Bookmarks,
                "[SearchIgnore]" => { section = S::Ignore; gitignore.clear(); },
                _ => {
                    let (k, v) = str::split_once(line, '=').unwrap_or(("",""));
                    let (k, v) = (k.trim(), v.trim());
                    match section {
                        S::Commands => {
                            if k == "Terminal" {
                                terminal = v.to_string();
                            } else {
                                cmds.push(Cmd::new(k, v));
                            }
                        },
                        S::Bookmarks => bookmarks.push(Bookmark::new(k,v)),
                        S::Ignore => {gitignore += line; gitignore += "\n"; },
                        S::Settings => match k {
                            "thumbnail_size" => { opts_missing -= 1; thumb_size = v.parse().unwrap() },
                            "dpi_scale" => { opts_missing -= 1; dpi_scale = v.parse().unwrap() },
                            "respect_gitignore" => { opts_missing -= 1; respect_gitignore = v.parse().unwrap() },
                            "show_hidden" => { opts_missing -= 1; show_hidden = v.parse().unwrap() },
                            "fuzzy_search" => { opts_missing -= 1; fuzzy_search = v.parse().unwrap() },
                            "recursive_search" => { opts_missing -= 1; recursive_search = v.parse().unwrap() },
                            "delete_confirmation" => {
                                opts_missing -= 1;
                                delete_confirmation = match v.to_lowercase().as_str() {
                                    "true" => DelConfirm::Always,
                                    "key" => DelConfirm::Key,
                                    "click" => DelConfirm::Click,
                                    _ => DelConfirm::Never,
                                }
                            },
                            "icon_view" => { opts_missing -= 1; icon_view = v.parse().unwrap() },
                            "resizeable" => {
                                opts_missing -= 1;
                                resizeable = match v.to_lowercase().as_str() {
                                    "true" => TriBool::True,
                                    "false" => TriBool::False,
                                    _ => TriBool::OnlyNotPortal,
                                }
                            },
                            "window_size" => {
                                opts_missing -= 1;
                                if !match str::split_once(v, 'x') {
                                    Some(wh) => match (wh.0.parse::<f32>(), wh.1.parse::<f32>()) {
                                        (Ok(w),Ok(h)) => {window_size = Size {width: w, height: h}; true},
                                        (_,_) => false,
                                    }
                                    None => false,
                                } { eprintln!("window_size must have format WIDTHxHEIGHT"); }
                            }
                            "sort_by" => {
                                opts_missing -= 1;
                                sort_by = match v {
                                    "name_desc" => 2,
                                    "age_asc" => 3,
                                    "age_desc" => 4,
                                    _ => 1,
                                }
                            },
                            "icon_theme" => {
                                opts_missing -= 1;
                                icon_theme = if v.is_empty() { None } else { Some(v.to_string()) };
                            },
                            "font_name" => {
                                opts_missing -= 1;
                                font_name = if v.is_empty() { None } else { Some(v.to_string()) };
                            },
                            "auto_icon_threshold" => {
                                opts_missing -= 1;
                                auto_icon_threshold = if v.is_empty() { None } else { Some(v.parse().unwrap_or(0)) };
                            },
                            "command_confirmation" => {
                                opts_missing -= 1;
                                command_confirmation = v.parse().unwrap_or(false);
                            },
                            _ => {},
                        },
                    }
                },
            }
        }
        cli(&matches);
        if let Some(g) = matches.opt_str("g") {
            if !match str::split_once(g.as_str(), 'x') {
                Some(wh) => match (wh.0.parse::<f32>(), wh.1.parse::<f32>()) {
                    (Ok(w),Ok(h)) => {window_size = Size {width: w, height: h}; true},
                    (_,_) => false,
                }
                None => false,
            } { eprintln!("geometry flag must have format WIDTHxHEIGHT"); }
        }

        if let Err(_) = tpath.metadata() {
            std::fs::create_dir_all(&tpath).unwrap();
        };
        if bookmarks.is_empty() {
            bookmarks.push(Bookmark::new("Home", &home));
            bookmarks.push(Bookmark::new("Downloads", Path::new(&home).join("Downloads").to_string_lossy().as_ref()));
            bookmarks.push(Bookmark::new("Documents", Path::new(&home).join("Documents").to_string_lossy().as_ref()));
            bookmarks.push(Bookmark::new("Pictures", Path::new(&home).join("Pictures").to_string_lossy().as_ref()));
        }
        if matches.opt_present("u") {
            resizeable_flag = Some(false);
        } else if matches.opt_present("r") {
            resizeable_flag = Some(true);
        }
        if matches.opt_present("l") {
            icon_view = false;
        } else if matches.opt_present("n") {
            icon_view = true;
        }
        if let Some(v) = matches.opt_str("a") {
            icon_view = false;
            auto_icon_threshold = if v.is_empty() { None } else { Some(v.parse().unwrap_or(0)) };
        }
        Config {
            mode: Mode::from(matches.opt_str("m")),
            path: matches.opt_str("p").unwrap_or(pwd),
            title: matches.opt_str("t").unwrap_or("File Picker".to_string()),
            id: matches.opt_str("i").unwrap_or("pikeru".to_string()),
            keep_open: matches.opt_present("k"),
            forget_changes: matches.opt_present("f"),
            do_index: !matches.opt_present("x"),
            cmds,
            terminal,
            bookmarks,
            sort_by,
            thumb_size,
            window_size,
            dpi_scale: dpi_scale.into(),
            gitignore,
            respect_gitignore,
            icon_view,
            need_update: opts_missing > 0,
            home,
            resizeable,
            resizeable_flag,
            show_hidden,
            fuzzy_search,
            recursive_search,
            delete_confirmation,
            show_sidebar: !matches.opt_present("s"),
            icon_theme,
            font_name,
            auto_icon_threshold,
            command_confirmation,
            no_cache: matches.opt_present("no-cache"),
        }
    }

    fn update(self: &mut Config, force: bool) {
        if self.forget_changes || !self.need_update && !force {
            return;
        }
        self.need_update = false;
        let mut conf = String::from("# Commands from the cmd menu will substitute the follwong values from the selected files before running.
# Paths and filenames are already quoted for you when using lowercase like [path],
# or unquoted when capitalized like [Path].
# [path] is full file path
# [name] is the filename without full path
# [dir] is the current directory without trailing slash
# [part] is the filename without path or extension
# [ext] is the file extension, including the period
# Terminal = <command> sets the terminal emulator to open in the current directory.
#   Leave blank (no Terminal entry or 'Terminal =') to auto-detect a suitable terminal.
[Commands]\n");
        conf.push_str("Terminal = ");
        conf.push_str(&self.terminal);
        conf.push('\n');
        self.cmds.iter().skip(6).for_each(|cmd| {
            conf.push_str(&cmd.label);
            conf.push_str(" = ");
            conf.push_str(&cmd.cmd);
            conf.push('\n');
        });
        conf.push_str("\n[Settings]\n");
        conf.push_str(format!(
"dpi_scale = {}
window_size = {}x{}
thumbnail_size = {}
sort_by = {}
respect_gitignore = {}
icon_view = {}
show_hidden = {}
fuzzy_search = {}
recursive_search = {}
# delete_confirmation can be true|false|key|click
delete_confirmation = {}
# command_confirmation: ask before running user-specified commands on files
command_confirmation = {}
icon_theme = {}
font_name = {}
# resizeable can be true|false|sometimes. \"sometimes\" is only unresizeable when launched by the xdg portal.
# This makes tiling window managers give it a floating window instead of tiling it.
resizeable = {}
# auto_icon_threshold: if the number of visible image files is >= this value, automatically switch to icon view. leave blank to disable.
auto_icon_threshold = {}
",
                self.dpi_scale,
                self.window_size.width as i32, self.window_size.height as i32,
                self.thumb_size as i32,
                match self.sort_by { 1=>"name_asc", 2=>"name_desc", 3=>"age_asc", 4=>"age_desc", _=>"" },
                self.respect_gitignore,
                self.icon_view,
                self.show_hidden,
                self.fuzzy_search,
                self.recursive_search,
                self.delete_confirmation,
                self.command_confirmation,
                self.icon_theme.as_deref().unwrap_or(""),
                self.font_name.as_deref().unwrap_or(""),
                self.resizeable,
                self.auto_icon_threshold.map_or("".to_string(), |n| n.to_string())
                    ).as_str());
        conf.push_str("\n# The SearchIgnore section uses gitignore syntax rather than ini.
# The respect_gitignore setting only toggles .gitignore files, not this section.\n[SearchIgnore]\n");
        conf.push_str(self.gitignore.as_str());
        conf.push_str("\n[Bookmarks]\n");
        self.bookmarks.iter().for_each(|bm| {
            conf.push_str(&bm.label);
            conf.push_str(" = ");
            conf.push_str(&bm.path);
            conf.push('\n');
        });
        let home = std::env::var("HOME").unwrap();
        let confpath = Path::new(&home).join(".config").join("pikeru.conf");
        fs::write(confpath, conf.as_bytes()).unwrap();
        if !force {
            eprintln!("updated config file with new setting");
        }
    }
}

#[derive(PartialEq)]
enum Mode {
    File,
    Files,
    Save,
    Dir,
}
impl Mode {
   fn from(opt: Option<String>) -> Self {
       match opt {
           None => Self::Files,
           Some(s) => {
               match s.as_str() {
                   "file" => Self::File,
                   "files" => Self::Files,
                   "save" => Self::Save,
                   "dir" => Self::Dir,
                   _ => die!("Invalid mode: {}. Need one of [file, files, save, dir]", s),
               }
           }
       }
   }
}

#[derive(Clone, Debug)]
enum SearchEvent {
    NewItems(Vec<String>, u8),
    AddItems(Vec<String>),
    NewView(Vec<usize>),
    AddView(Vec<usize>),
    AddSemantics(Vec<(String,String)>),
    Results(Vec<(usize, i64)>, u8, usize, String, u64),
    Search(String, u64, bool),
}

#[derive(Debug, Clone)]
enum Message {
    LoadDir,
    LoadBookmark(usize),
    EditBookmark(usize),
    UpdateBookmark(usize),
    NewBmPathInput(String),
    NewBmLabelInput(String),
    Goto,
    Select(SelType),
    OverWriteOK,
    Delete,
    DeleteConfirmOK,
    CommandConfirmOK,
    Cancel,
    UpDir,
    DownDir,
    NewDir(bool),
    Rename,
    NewPathInput(String),
    Init((USender<FItem>, USender<Inochan>, USender<SearchEvent>, USender<RecMsg>)),
    NextItem(FItem),
    LoadThumbs,
    LeftPreClick(String),
    LeftClick(String, bool),
    MiddleClick(String),
    /// None means the preview pane itself was clicked.
    RightClick(Option<String>),
    PathTxtInput(String),
    SearchTxtInput(String),
    Shift(bool),
    Ctrl(bool),
    DropBookmark(usize, Point),
    DeleteBookmark(usize),
    HandleZones(usize, Vec<(Id, iced::Rectangle)>),
    NextImage(i64),
    Scrolled(scrollable::Viewport),
    PositionInfo(Pos, Rectangle, Rectangle),
    Sort(i32),
    ChangeView,
    ArrowKey(Named),
    ShowHidden(bool),
    SetRecursive(bool),
    SetFuzzySearch(bool),
    RunCmd(usize),
    InoDelete(String),
    InoCreate(String),
    Thumbsize(f32),
    CloseModal,
    IconThemeSelected(String),
    FontSelected(String),
    ToggleThemePane,
    StartDiscovery,
    DiscoveryComplete((Vec<String>, Vec<(String, PathBuf)>)),
    SearchResult(Box<SearchEvent>),
    NextRecurse(Vec<FItem>, u8),
    RecurseDone,
    PageUp,
    PageDown,
    Spacebar,
    FocusFilepath,
    FocusSearch,
    CycleBookmark,
    CycleBookmarkBack,
    Dummy,
}

#[derive(Clone, Debug)]
enum Pos {
    Content(bool),
    Item,
    Row(u32, usize),
}

enum SubState {
    Starting,
    Ready((UReceiver<FItem>,UReceiver<Inochan>,UReceiver<SearchEvent>,UReceiver<RecMsg>)),
}

#[derive(PartialEq)]
enum ImgType {
    Norm,
    Vid,
    Svg,
    Pdf,
    Epub,
}

#[derive(Debug, Clone, Default, PartialEq)]
enum FType {
    File,
    Image,
    PdfEpub,
    Dir,
    #[default]
    Unknown,
    NotExist,
}

#[derive(Debug, Clone, Default)]
struct FItemb {
    path: String,
    label: String,
    ftype: FType,
    thumb_handle: Option<Handle>,
    thumb_loading: bool,
    items_idx: usize,
    display_idx: usize,
    sel: bool,
    nav_id: u8,
    mtime: i64,
    size: u64,
    view_id: u64,
    vid: bool,
    gif: bool,
    svg: bool,
    hidden: bool,
    recursed: bool,
    unicode: bool,
}
#[derive(Debug, Clone, Default)]
struct FItem(Box<FItemb>);
impl Deref for FItem {
    type Target = FItemb;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl DerefMut for FItem {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

struct Icons {
    // Generic bucket icons (used when no themed icon is found)
    folder: Handle,
    doc: Handle,
    unknown: Handle,
    error: Handle,
    audio: Handle,
    // Per-MIME-type icons loaded from the icon theme
    archive: Handle,
    code: Handle,
    pdf_icon: Handle,
    epub_icon: Handle,
    video: Handle,
    image: Handle,
    // UI icons (bundled)
    thumb_dir: String,
    settings: svg::Handle,
    updir: svg::Handle,
    newdir: svg::Handle,
    cmds: svg::Handle,
    goto: svg::Handle,
    cando_pdf: bool,
    cando_epub: bool,
    // Icon theme name for dynamic lookups
    theme_name: Option<String>,
    // Whether to skip the thumbnail cache entirely
    no_cache: bool,
}

struct Bookmark {
    label: String,
    path: String,
    id: CId,
}

#[derive(Debug)]
struct Cmd {
    label: String,
    cmd: String,
    builtin: bool,
}

#[derive(PartialEq)]
enum FModal {
    None,
    NewDir,
    OverWrite,
    Rename(String),
    Error(String),
    EditBookmark(usize),
    DeleteConfirm(Vec<String>),
    CommandConfirm(String),
}

#[derive(PartialEq, Debug, Clone)]
enum SelType {
    Button,
    Click,
    TxtEntr,
}

#[derive(Default)]
struct LastClicked {
    iidx: usize,
    didx: usize,
    new: bool,
    nav_id: u8,
    size: Option<String>,
}

#[derive(PartialEq)]
enum RecState {
    Run,
    Stop,
}

#[proxy(
    interface = "org.freedesktop.impl.portal.SearchIndexer",
    default_service = "org.freedesktop.impl.portal.desktop.pikeru",
    default_path = "/org/freedesktop/portal/desktop"
)]
trait Indexer {
    async fn update(&mut self, path: &Vec<&str>) -> Result<()>;
    async fn clear_queue(&self) -> Result<()>;
    async fn configure(&mut self, respect_gitignore: bool, ignore: &str) -> Result<()>;
}
struct IndexProxy<'a> {
    proxy: Option<IndexerProxy<'a>>,
    done: HashSet<String>,
    sql: Option<rusqlite::Connection>,
}
impl<'a> IndexProxy<'a> {

    async fn new(do_index: bool) -> Self {
        let proxy = if do_index {
            async {
                let conn = Connection::session().await.ok()?;
                let prox = IndexerProxy::new(&conn).await.ok()?;
                Some(prox)
            }.await
        } else { None };
        let home = std::env::var("HOME").unwrap();
        let idxfile = Path::new(&home).join(".cache").join("pikeru").join("index.db");
        let sql = match rusqlite::Connection::open(&idxfile) {
            Ok(con) => Some(con),
            Err(_) => None,
        };
        Self {
            proxy,
            done: HashSet::new(),
            sql,
        }
    }

    fn clear_queue() {
        let conn = match blocking::Connection::session() {
            Ok(s) => s,
            Err(e) => die!("Error: {:?}", e),
        };
        let prox = match IndexerProxyBlocking::new(&conn) {
            Ok(s) => s,
            Err(e) => die!("Error: {:?}", e),
        };
        match prox.clear_queue() {
            Err(e) => eprintln!("Error:{}", e),
            Ok(_) => eprintln!("Cleared indexing queue."),
        }
    }

    async fn configure(&mut self, respect_gitignore: bool, ignore: &str) {
        if let Some(ref mut prox) = self.proxy {
            match prox.configure(respect_gitignore, ignore).await {
                Ok(_) => {},
                Err(e) => {
                    eprintln!("{}", e);
                    self.proxy = None;
                },
            }
        } 
    }

    async fn update(&mut self, dirs: &Vec<String>) -> Vec<(String,String)> {
        let mut placeholders = String::new();
        let mut i = 0;
        let filtered = dirs.iter().filter(|p|{
                let needed = self.done.insert(p.to_string());
                match (needed, &self.sql) {
                    (true, Some(_)) => {
                        i += 1;
                        placeholders = format!("{}{}?{}", placeholders, if i>1 {","} else {""}, i);
                    },
                    (_,_) => {},
                }
                needed
            }).map(|s|s.as_str()).collect::<Vec::<&str>>();
        if filtered.is_empty() { return Vec::new(); }

        if let Some(ref mut prox) = self.proxy {
            match prox.update(&filtered).await {
                Ok(_) => {},
                Err(e) => {
                    eprintln!("{}", e);
                    self.proxy = None;
                },
            }
        } 
        if let Some(sql) = &self.sql {
            let qtext = format!("select concat(dir, '/', fname), description from descriptions where dir in ({})", placeholders);
            let mut query = match sql.prepare(qtext.as_str()) {
                Ok(q) => q,
                Err(_) => return Vec::new(),
            };
            let qmap = query.query_map(rusqlite::params_from_iter(filtered.iter()), |row|{
                Ok((row.get(0)?, row.get(1)?))
            });
            match qmap {
                Ok(q) => q.filter_map(|r|r.ok()).collect(),
                Err(_) => Vec::new(),
            }
        } else {
            Vec::new()
        }
    }
}

enum Preview {
    None,
    Svg(svg::Handle),
    Image(Handle),
    Gif(iced_gif::Frames),
}

#[derive(Debug, Default)]
struct Rowsize {
    ready: bool,
    end_pos: f32,
    pos: f32,
}

#[derive(Debug)]
struct RowSizes {
    rows: Vec<Rowsize>,
    num_ready: usize,
    next_send: usize,
    last_recv: usize,
    view_counter: u32,
    cols: usize,
}
impl RowSizes {
    fn reset(self: &mut Self, samecols: bool) {
        self.rows.clear();
        self.next_send = 0;
        self.last_recv = 0;
        self.num_ready = 0;
        self.view_counter = self.view_counter.wrapping_add(1);
        if !samecols {
            self.cols = 0;
        }
    }
    fn checkcols(self: &mut Self, newcols: usize) {
        if self.cols != newcols {
            self.reset(false);
            self.cols = newcols;
        }
    }
    fn new() -> Self {
        Self {
            rows: vec![],
            next_send: 0,
            last_recv: 0,
            num_ready: 0,
            view_counter: 0,
            cols: 0,
        }
    }
}

#[derive(Default)]
struct Measurements {
    total_height: f32,
    total_width: f32,
    max_cols: usize,
}

#[derive(Default)]
struct NewPath {
    full_path: String,
    basename: String,
}

struct FilePicker {
    conf: Config,
    scroll_id: scrollable::Id,
    items: Vec<FItem>,
    displayed: Vec<usize>,
    dirs: Vec<String>,
    pathbar: String,
    searchbar: String,
    search_running: bool,
    search_request: u64,
    recurse_state: RecState,
    thumb_sender: Option<USender<FItem>>,
    nproc: usize,
    last_loaded: usize,
    last_clicked: LastClicked,
    icons: Arc<Icons>,
    clicktimer: ClickTimer,
    ctrl_pressed: bool,
    shift_pressed: bool,
    nav_id: u8,
    view_id: u64,
    view_image: (usize, Preview),
    scroll_offset: scrollable::AbsoluteOffset,
    ino_updater: Option<USender<Inochan>>,
    search_commander: Option<USender<SearchEvent>>,
    recurse_updater: Option<USender<RecMsg>>,
    save_filename: Option<String>,
    select_button: String,
    new_path: NewPath,
    new_bm_label: String,
    new_bm_path: String,
    modal: FModal,
    dir_history: Vec<Vec<String>>,
    content_viewport: Rectangle,
    content_y: f32,
    content_height: f32,
    show_goto: bool,
    goto_paths: Vec<String>,
    show_theme_pane: bool,
    discovering_themes_and_fonts: bool,
    enable_sel_button: bool,
    row_sizes: RefCell<RowSizes>,
    pos_state: RefCell<Measurements>,
    icon_themes: Option<Vec<String>>,
    font_names: Option<Vec<(String, PathBuf)>>,
    font: Option<iced::Font>,
    search_id: text_input::Id,
    filepath_id: text_input::Id,
    unfocus_id: text_input::Id,
    new_dir_id: text_input::Id,
    rename_id: text_input::Id,
    clipboard_paths: Vec<String>,
    clipboard_cut: bool,
    pending_delete_paths: Vec<String>,
    pending_cmd: Option<usize>,
}

impl Application for FilePicker {
    type Executor = executor::Default;
    type Message = Message;
    type Theme = iced::Theme;
    type Flags = Config;

    fn new(conf: Self::Flags) -> (Self, iced::Command<Self::Message>) {
        let pathstr = conf.path.clone();
        let path = Path::new(&pathstr);
        let mut window_size = conf.window_size;
        window_size.width *= conf.dpi_scale as f32;
        window_size.height *= conf.dpi_scale as f32;
        let startdir = if path.is_dir() {
            path.to_string_lossy().to_string()
        } else {
            match path.parent() {
                Some(pth) => pth.to_string_lossy().to_string(),
                None => conf.home.as_str().to_string(),
            }
        };
        let ts = conf.thumb_size;
        let save_filename = if conf.saving() {
            if path.is_dir() {
                None
            } else {
                if let Some(fname) = path.file_name() {
                    Some(fname.to_string_lossy().to_string())
                } else { None }
            }
        } else {
            None
        };
        let select_button = match conf.mode {
            Mode::Files|Mode::File => "Open",
            Mode::Save => "Save",
            Mode::Dir => "Select",
        }.to_string();
        let saving = conf.saving();
        let enable_sel_button = conf.saving() || conf.dir();
        let search_id = text_input::Id::unique();
        let filepath_id = text_input::Id::unique();
        let unfocus_id = text_input::Id::unique();
        let new_dir_id = text_input::Id::unique();
        let rename_id = text_input::Id::unique();
        let icon_theme = conf.icon_theme.clone();
        let no_cache = conf.no_cache;
        (
            Self {
                conf,
                items: vec![],
                displayed: vec![],
                thumb_sender: None,
                nproc: num_cpus::get() * 2,
                dirs: vec![startdir],
                last_loaded: 0,
                last_clicked: LastClicked::default(),
                pathbar: String::new(),
                searchbar: String::new(),
                search_running: false,
                search_request: 0,
                recurse_state: RecState::Stop,
                icons: Arc::new(Icons::new(ts, icon_theme, no_cache)),
                clicktimer: ClickTimer::default(),
                ctrl_pressed: false,
                shift_pressed: false,
                scroll_id: scrollable::Id::unique(),
                nav_id: 0,
                view_id: 0,
                view_image: (0, Preview::None),
                scroll_offset: scrollable::AbsoluteOffset{x: 0.0, y: 0.0},
                ino_updater: None,
                search_commander: None,
                recurse_updater: None,
                save_filename,
                select_button,
                modal: FModal::None,
                new_path: Default::default(),
                dir_history: vec![],
                new_bm_path: String::new(),
                new_bm_label: String::new(),
                content_viewport: Rectangle::default(),
                content_height: 0.0,
                content_y: 0.0,
                show_goto: false,
                goto_paths: vec![],
                show_theme_pane: false,
                discovering_themes_and_fonts: false,
                enable_sel_button,
                row_sizes: RefCell::new(RowSizes::new()),
                pos_state: RefCell::new(Measurements::default()),
                icon_themes: None,
                font_names: None,
                font: None,
                search_id: search_id.clone(),
                filepath_id: filepath_id.clone(),
                unfocus_id,
                new_dir_id: new_dir_id.clone(),
                rename_id: rename_id.clone(),
                clipboard_paths: vec![],
                clipboard_cut: false,
                pending_delete_paths: vec![],
                pending_cmd: None,
            },
            Command::batch({
                let mut cmds = vec![iced::window::resize(iced::window::Id::MAIN, window_size)];
                if saving {
                    cmds.push(text_input::focus(filepath_id));
                } else {
                    cmds.push(text_input::focus(search_id));
                }
                cmds
            })
        )
    }

    fn theme(&self) -> iced::Theme {
        iced::Theme::Dark
    }

    fn title(&self) -> String {
        self.conf.title.clone()
    }

    fn update(&mut self, message: Self::Message) -> iced::Command<Self::Message> {
        match message {
            Message::Thumbsize(size) => {
                self.conf.thumb_size = (size / 10.0).round() * 10.0;
                self.conf.need_update = true;
                self.row_sizes.borrow_mut().reset(false);
            },
            Message::InoCreate(file) => {
                if self.item_by_path(&file).is_some() {
                    return Command::none();
                }
                let mut item = FItem::new(file.as_str().into(), self.nav_id);
                let idx = self.items.len();
                let searchable = self.conf.show_hidden || !item.hidden;
                let visible = self.searchbar.is_empty() && searchable;
                item.items_idx = idx;
                if visible {
                    item.display_idx = self.displayed.len();
                    self.displayed.push(idx);
                }
                self.items.push(item);
                self.add_searcher_items(vec![file], if searchable { vec![idx] } else { vec![] });
                self.refresh_search();
                if visible {
                    self.row_sizes.borrow_mut().reset(true);
                    return self.update(Message::LoadThumbs);
                }
            },
            Message::InoDelete(file) => {
                if let Some(i) = self.items.iter().position(|x|x.path == file) {
                    self.clicktimer.forget(&file);
                    let was_previewed = self.view_image.0 == i;
                    // The item may not be in displayed (e.g. hidden, or
                    // filtered out by the search); find its display position
                    // if it is.
                    let was_viewed = self.displayed.iter().any(|&di| di == i);
                    let dix = if was_viewed { self.itod(i) } else { 0 };
                    // Only items *after* the deleted one shift down; using >=
                    // would underflow when deleting the first item. Display
                    // positions only shift if the deleted item was on screen.
                    self.items.iter_mut().for_each(|m|{
                        if m.items_idx > i { m.items_idx-=1 };
                        if was_viewed && m.display_idx != usize::MAX && m.display_idx > dix { m.display_idx-=1 };
                    });
                    self.displayed.iter_mut().for_each(|m| if *m > i { *m-=1 });
                    self.items.remove(i);
                    // Keep view_image pointing at the same item when a
                    // preceding item is removed.
                    if !was_previewed && self.view_image.0 > i {
                        self.view_image.0 -= 1;
                    }
                    if was_viewed {
                        self.displayed.remove(dix);
                        if dix < self.last_loaded {
                            self.last_loaded -= 1;
                        }
                        // Select an adjacent item so sequential deletes work
                        // smoothly. While previewing, jump to the next
                        // previewable item; otherwise just move to the next
                        // item in the list.
                        let adjacent = if was_previewed {
                            self.find_adjacent_preview(dix)
                        } else {
                            self.find_adjacent_item(dix).map(|ii| (ii, Preview::None))
                        };
                        match adjacent {
                            Some((ii, pv)) => {
                                if was_previewed {
                                    self.view_image = (ii, pv);
                                }
                                // Clear any remaining selections before selecting the new one
                                self.items.iter_mut().for_each(|m| m.sel = false);
                                self.click_item(ii, false, false, true);
                            },
                            None => {
                                if was_previewed {
                                    self.view_image = (0, Preview::None);
                                }
                                self.items.iter_mut().for_each(|m| m.sel = false);
                            },
                        }
                    } else if was_previewed {
                        // The previewed item was removed while it was not on
                        // screen (hidden/filtered); close the preview.
                        self.view_image = (0, Preview::None);
                    }
                    self.update_searcher_items();
                    self.request_search();
                }
            },
            Message::RunCmd(i) => return self.run_command(i),
            Message::Delete => {
                let selected: Vec<String> = self.items.iter().filter(|item| item.sel).map(|item| item.path.clone()).collect();
                if self.conf.delete_confirmation.need_confirm(true) {
                    self.pending_delete_paths = selected;
                    self.modal = FModal::DeleteConfirm(self.pending_delete_paths.clone());
                    return Command::none();
                }
                for path in &selected {
                    if let Err(e) = OsCmd::new("rm").arg("-rf").arg(path).output() {
                        eprintln!("Error deleting {}: {}", path, e);
                    }
                }
            },
            Message::DeleteConfirmOK => {
                let paths = mem::take(&mut self.pending_delete_paths);
                for path in &paths {
                    if let Err(e) = OsCmd::new("rm").arg("-rf").arg(path).output() {
                        eprintln!("Error deleting {}: {}", path, e);
                    }
                }
                self.modal = FModal::None;
            },
            Message::CommandConfirmOK => {
                self.modal = FModal::None;
                if let Some(cmd_idx) = self.pending_cmd {
                    let cmd = self.run_command(cmd_idx);
                    self.pending_cmd = None;
                    return cmd;
                }
            },
            Message::Dummy => {},
            Message::IconThemeSelected(theme) => {
                let theme = if theme == "None" { None } else { Some(theme) };
                self.conf.icon_theme = theme.clone();
                self.conf.need_update = true;
                // Reload icons with the new theme
                self.icons = Arc::new(Icons::new(self.conf.thumb_size, theme, self.conf.no_cache));
                // Re-load current directory to refresh folder icons
                return self.update(Message::LoadDir);
            }
            Message::FontSelected(font_name) => {
                let font_name = if font_name == "System default" {
                    None
                } else {
                    Some(font_name)
                };
                self.conf.font_name = font_name.clone();
                self.conf.need_update = true;

                if let Some(name) = font_name {
                    if let Some((_, path)) = self.font_names.iter().flat_map(|f| f.iter()).find(|(n, _)| n == &name) {
                        match std::fs::read(path) {
                            Ok(bytes) => {
                                if let Some(internal_name) = theme::get_font_internal_name(path) {
                                    // Leak the internal name so we can reference it as &'static str
                                    let static_name: &'static str = Box::leak(internal_name.into_boxed_str());
                                    let load_cmd = iced::font::load(bytes);
                                    self.font = Some(iced::Font::with_name(static_name));
                                    return Command::batch(vec![
                                        load_cmd.map(move |result| {
                                            match result {
                                                Ok(_) => Message::Dummy,
                                                Err(_) => {
                                                    eprintln!("Failed to load font '{}'", name);
                                                    Message::Dummy
                                                }
                                            }
                                        }),
                                    ]);
                                } else { eprintln!("Font '{}' has no internal name table", name); }
                            }
                            Err(e) => { eprintln!("Failed to read font file {}: {}", path.display(), e); }
                        }
                    } else { eprintln!("Font '{}' not found in available fonts", name); }
                } else {
                    self.font = None;
                }
                return Command::none();
            }
            Message::StartDiscovery => {
                if (self.icon_themes.is_none() || self.font_names.is_none()) && !self.discovering_themes_and_fonts {
                    self.discovering_themes_and_fonts = true;
                    let existing_themes = self.icon_themes.clone();
                    let existing_fonts = self.font_names.clone();
                    return Command::perform(
                        async move { theme::discover_themes_async(existing_themes, existing_fonts).await },
                        Message::DiscoveryComplete,
                    );
                }
                return Command::none();
            }
            Message::ToggleThemePane => {
                self.show_theme_pane = !self.show_theme_pane;
                return Command::none();
            }
            Message::DiscoveryComplete((themes, fonts)) => {
                self.icon_themes = Some(themes);
                self.font_names = Some(fonts);
                self.discovering_themes_and_fonts = false;
                return Command::none();
            }
            Message::SetRecursive(rec) => {
                self.conf.recursive_search = rec;
                self.conf.need_update = true;
                if let Some(rs) = self.recurse_updater.as_ref() {
                    if rs.send(RecMsg::SetRecursive(rec)).is_err() {
                        self.recurse_updater = None;
                    }
                }
                self.update_searcher_visible(self.search_candidates());
            },
            Message::SetFuzzySearch(fuzzy) => {
                self.conf.fuzzy_search = fuzzy;
                self.conf.need_update = true;
                self.request_search();
            },
            Message::ShowHidden(show) => {
                self.conf.show_hidden = show;
                self.conf.need_update = true;
                if !show {
                    self.enable_sel_button = self.conf.saving() || self.conf.dir() || self.items.iter().any(|item|item.sel);
                }
                let displayed = self.search_candidates();
                self.update_searcher_visible(displayed);
                if self.searchbar.is_empty() {
                    self.displayed = self.directory_view();
                    self.prune_selection();
                    return self.update(Message::Sort(self.conf.sort_by));
                }
            },
            Message::ChangeView => {
                self.conf.icon_view = !self.conf.icon_view;
                self.conf.need_update = true;
            },
            Message::Sort(i) => {
                // Only items in the view have a display position.
                self.items.iter_mut().for_each(|item| item.display_idx = usize::MAX);
                match i {
                    1 => self.displayed.sort_by(|a:&usize,b:&usize| unsafe {
                        let x = self.items.get_unchecked(*a);
                        let y = self.items.get_unchecked(*b);
                        y.isdir().cmp(&x.isdir()).then_with(||x.path.cmp(&y.path))
                    }),
                    2 => self.displayed.sort_by(|a:&usize,b:&usize| unsafe {
                        let x = self.items.get_unchecked(*a);
                        let y = self.items.get_unchecked(*b);
                        y.isdir().cmp(&x.isdir()).then_with(||y.path.cmp(&x.path))
                    }),
                    3 => self.displayed.sort_by(|a:&usize,b:&usize| unsafe {
                        let x = self.items.get_unchecked(*a);
                        let y = self.items.get_unchecked(*b);
                        y.isdir().cmp(&x.isdir()).then_with(||y.mtime.partial_cmp(&x.mtime).unwrap())
                    }),
                    4 => self.displayed.sort_by(|a:&usize,b:&usize| unsafe {
                        let x = self.items.get_unchecked(*a);
                        let y = self.items.get_unchecked(*b);
                        y.isdir().cmp(&x.isdir()).then_with(||x.mtime.partial_cmp(&y.mtime).unwrap())
                    }),
                    _ => unreachable!(),
                };
                self.displayed.iter().enumerate().for_each(|(i,j)|unsafe{self.items.get_unchecked_mut(*j)}.display_idx = i);
                self.conf.need_update |= i != self.conf.sort_by;
                self.conf.sort_by = i;
                self.row_sizes.borrow_mut().reset(true);
                return self.update(Message::LoadThumbs);
            },
            Message::PositionInfo(elem, widget, viewport) => {
                match elem {
                    Pos::Item => {
                        self.content_viewport = viewport;
                        if self.last_clicked.new {
                            self.last_clicked.new = false;
                            return self.keep_in_view(widget, viewport);
                        }
                    },
                    Pos::Content(clicked_offscreen) => {
                        self.content_height = widget.height;
                        self.content_y = widget.y;
                        self.content_viewport.height = widget.height;
                        if self.last_clicked.new && self.last_clicked.nav_id == self.nav_id && clicked_offscreen {
                            self.last_clicked.new = false;
                            let ii = self.last_clicked.iidx;
                            if let Some(rect) = self.itopos(ii) {
                                return self.keep_in_view(rect, self.content_viewport);
                            }
                        }
                    },
                    Pos::Row(counter, i) => {
                        let mut rs = self.row_sizes.borrow_mut();
                        if counter == rs.view_counter {
                            if rs.rows.len() <= i {
                                rs.rows.resize_with(self.num_rows(self.pos_state.borrow().max_cols),
                                                    Rowsize::default);
                            }
                            if i > rs.last_recv+1 {
                                rs.next_send = rs.last_recv+1;
                            } else if !rs.rows[i].ready {
                                rs.last_recv = i;
                                rs.num_ready += 1;
                                let pos = widget.y - self.content_y;
                                rs.rows[i] = Rowsize {
                                    ready: true,
                                    end_pos: pos + widget.height,
                                    pos,
                                };
                            }
                        }
                    },
                }
            },
            Message::Scrolled(viewport) => {
                self.update_scroll(viewport.absolute_offset().y);
            },
            Message::PageUp => {
                let current = self.scroll_offset.y;
                let offset = scrollable::AbsoluteOffset{x:0.0, y:(current - self.content_height).max(0.0)};
                self.update_scroll(offset.y);
                return scrollable::scroll_to(self.scroll_id.clone(), offset);
            },
            Message::PageDown => {
                let current = self.scroll_offset.y;
                let end = if self.conf.icon_view {
                    self.row_sizes.borrow().rows.last().map_or(self.content_height, |r|r.end_pos)
                } else {
                    self.displayed.len() as f32 * ROW_HEIGHT
                };
                let mut newpos = current + self.content_height;
                let max = end - self.content_height;
                if max >= 0.0 { newpos = newpos.min(max); }
                let offset = scrollable::AbsoluteOffset{x:0.0, y:newpos};
                self.update_scroll(offset.y);
                return scrollable::scroll_to(self.scroll_id.clone(), offset);
            },
            Message::FocusFilepath => {
                return text_input::focus(self.filepath_id.clone());
            }
            Message::FocusSearch => {
                return text_input::focus(self.search_id.clone());
            }
            Message::CycleBookmark => {
                if self.conf.bookmarks.is_empty() {
                    return Command::none();
                }
                let current = self.dirs.first().map(|s| s.as_str());
                let idx = if let Some(dir) = current {
                    self.conf.bookmarks.iter().position(|bm| bm.path == dir)
                        .map(|i| (i + 1) % self.conf.bookmarks.len())
                        .unwrap_or(0)
                } else {
                    0
                };
                return self.update(Message::LoadBookmark(idx));
            }
            Message::CycleBookmarkBack => {
                if self.conf.bookmarks.is_empty() {
                    return Command::none();
                }
                let current = self.dirs.first().map(|s| s.as_str());
                let idx = if let Some(dir) = current {
                    self.conf.bookmarks.iter().position(|bm| bm.path == dir)
                        .map(|i| if i == 0 { self.conf.bookmarks.len() - 1 } else { i - 1 })
                        .unwrap_or(0)
                } else {
                    0
                };
                return self.update(Message::LoadBookmark(idx));
            }
            Message::Spacebar => {
                match self.view_image.1 {
                    Preview::None => {
                        if let Some(sel) = self.items.iter().find(|&item|item.sel) {
                            if sel.ftype == FType::Image {
                                self.view_image = (sel.items_idx, sel.preview());
                            }
                        }
                    }, _ => {
                        self.view_image = (0, Preview::None);
                        return scrollable::scroll_to(self.scroll_id.clone(), self.scroll_offset);
                    }
                }
            },
            Message::DropBookmark(idx, cursor_pos) => {
                return iced_drop::zones_on_point(
                    move |zones| Message::HandleZones(idx, zones),
                    cursor_pos, None, None,
                );
            }
            Message::DeleteBookmark(idx) => {
                self.rem_bookmark(idx);
                self.modal = FModal::None;
            },
            Message::EditBookmark(idx) => {
                self.modal = FModal::EditBookmark(idx);
                self.new_bm_path = self.conf.bookmarks[idx].path.clone();
                self.new_bm_label = self.conf.bookmarks[idx].label.clone();
            },
            Message::NewBmPathInput(path) => self.new_bm_path = path,
            Message::NewBmLabelInput(label) => self.new_bm_label = label,
            Message::UpdateBookmark(idx) => {
                let mut changed = false;
                if !self.new_bm_path.is_empty() {
                    changed = true;
                    self.conf.bookmarks[idx].path = mem::take(&mut self.new_bm_path);
                }
                if !self.new_bm_label.is_empty() {
                    changed = true;
                    self.conf.bookmarks[idx].label = mem::take(&mut self.new_bm_label);
                }
                self.modal = FModal::None;
                if changed {
                    self.conf.update(true);
                }
            },
            Message::LoadBookmark(idx) => {
                self.dir_history.push(mem::take(&mut self.dirs));
                self.dirs = vec![self.conf.bookmarks[idx].path.clone()];
                self.update_scroll(0.0);
                return self.update(Message::LoadDir);
            },
            Message::HandleZones(idx, zones) => {
                if zones.len() > 0 {
                    let targets: Vec<_> = self.conf.bookmarks.iter().enumerate().filter_map(|(i, bm)| {
                        if zones[0].0 == bm.id.clone().into() {
                            Some(i)
                        } else {None}
                    }).collect();
                    let target = if targets.len() > 0 {
                        Some(targets[0] as i32)
                    } else if zones[0].0 == Id::new("bookmarks") {
                        Some(-1)
                    } else { None };
                    self.add_bookmark(idx, target);
                }
            }
            Message::Init((fichan, inochan, search_res, more_files)) => {
                let (txino, watch_cmds) = unbounded_channel::<Inochan>();
                let (txsrch, search_cmds) = unbounded_channel::<SearchEvent>();
                let (txrec, recurse_cmds) = unbounded_channel::<RecMsg>();
                tokio::spawn(watch_inotify(watch_cmds, inochan));
                self.search_commander = Some(txsrch.clone());
                self.ino_updater = Some(txino);
                self.thumb_sender = Some(fichan);
                tokio::spawn(recursive_add(recurse_cmds, more_files, txrec.clone(), txsrch,
                                           self.conf.gitignore.clone(), self.conf.respect_gitignore, self.conf.do_index,
                                           self.conf.recursive_search));
                self.recurse_updater = Some(txrec);
                tokio::spawn(search_loop(search_cmds, search_res));
                return self.update(Message::LoadDir);
            },
            Message::PathTxtInput(txt) => self.pathbar = txt,
            Message::SearchTxtInput(txt) => {
                self.searchbar = txt;
                if self.searchbar.is_empty() {
                    self.search_running = false;
                    self.recurse_state = RecState::Stop;
                    self.displayed = self.directory_view();
                    self.prune_selection();
                    return self.update(Message::Sort(self.conf.sort_by));
                } else if !self.search_running {
                    self.request_search();
                    if self.search_running && self.recurse_state != RecState::Run {
                        if let Some(ru) = self.recurse_updater.as_ref() {
                            if ru.send(RecMsg::FetchMore(self.nav_id, true)).is_ok() {
                                self.recurse_state = RecState::Run;
                            }
                        }
                    }
                }
            },
            Message::SearchResult(res) => {
                if let SearchEvent::Results(res, nav_id, num_items, term, request) = *res {
                    // A newer request may have reindexed the items after a deletion.
                    if nav_id != self.nav_id || request != self.search_request || self.searchbar.is_empty() {
                        return Command::none();
                    }
                    self.search_running = false;
                    self.items.iter_mut().for_each(|item| item.display_idx = usize::MAX);
                    self.displayed = res.into_iter().take(1000).map(|(i, _)| i).collect();
                    for (di, &i) in self.displayed.iter().enumerate() {
                        self.items[i].display_idx = di;
                    }
                    self.prune_selection();
                    let _ = self.update(Message::LoadThumbs);
                    if term != self.searchbar || num_items != self.items.len() {
                        self.request_search();
                    }
                    self.row_sizes.borrow_mut().reset(true);
                }
            },
            Message::NextRecurse(mut next_items, nav_id) => {
                if nav_id == self.nav_id {
                    let mut new_displayed = vec![];
                    let paths = next_items.iter_mut().enumerate().map(|(i,fitem)| {
                        fitem.items_idx = self.items.len() + i;
                        if self.conf.recursive_search && (self.conf.show_hidden || !fitem.hidden) {
                            new_displayed.push(fitem.items_idx);
                        }
                        fitem.path.clone()
                    }).collect();
                    if self.search_commander.is_some() {
                        self.items.append(&mut next_items);
                        self.add_searcher_items(paths, new_displayed);
                        self.refresh_search();
                        if self.search_commander.is_some() && self.recurse_state != RecState::Stop {
                            if let Some(ru) = self.recurse_updater.as_ref() {
                                if ru.send(RecMsg::FetchMore(nav_id, true)).is_err() {
                                    self.recurse_updater = None;
                                }
                            }
                        }
                    }
                }
            },
            Message::RecurseDone => {
                self.recurse_state = RecState::Stop;
            },
            Message::Ctrl(pressed) => self.ctrl_pressed = pressed,
            Message::Shift(pressed) => self.shift_pressed = pressed,
            Message::ArrowKey(key) => {
                let didx = if self.items.iter().filter(|item|!item.recursed || !self.searchbar.is_empty()).any(|item|item.sel) {
                    let maxcols = self.pos_state.borrow().max_cols as i64;
                    let i = self.last_clicked.didx as i64;
                    match key {
                        ArrowUp => i - maxcols,
                        ArrowDown => i + maxcols,
                        ArrowLeft => i - 1,
                        ArrowRight => i + 1,
                        _ => -1,
                    }
                } else { 0 };
                match self.view_image.1 {
                    Preview::None => {},
                    _ => {
                        let step = didx - (self.last_clicked.didx as i64);
                        return self.update(Message::NextImage(step));
                    },
                }
                if didx >= 0 && didx < self.displayed.len() as i64 {
                    self.click_item(self.dtoi(didx as usize), self.shift_pressed, self.ctrl_pressed, false);
                }
            },
            Message::LoadThumbs => {
                let mut max_load = self.nproc.min(self.displayed.len());
                self.view_id = self.view_id.wrapping_add(1);
                let mut di: usize = 0;
                while di < self.displayed.len() && max_load > 0 {
                    let ii = self.displayed[di];
                    if self.start_thumbnail(ii) {
                        max_load -= 1;
                    }
                    di += 1;
                }
                self.last_loaded = di;
            },
            Message::NextItem(doneitem) => {
                if doneitem.nav_id == self.nav_id {
                    let target = match self.items.get(doneitem.items_idx) {
                        Some(item) if item.path == doneitem.path => Some(doneitem.items_idx),
                        _ => self.item_by_path(&doneitem.path),
                    };
                    let view_id = doneitem.view_id;
                    if let Some(i) = target {
                        self.items[i].finish_thumbnail(doneitem);
                    }
                    if view_id == self.view_id {
                        while self.last_loaded < self.displayed.len() {
                            let i = self.displayed[self.last_loaded];
                            self.last_loaded += 1;
                            if self.start_thumbnail(i) {
                                break;
                            }
                        }
                    }
                }
            },
            Message::Goto => {
                self.goto_paths = self.items.iter().filter(|item|item.sel).map(|item|item.path.clone()).collect();
                self.dir_history.push(mem::take(&mut self.dirs));
                self.dirs = self.items.iter().filter(|item|item.sel).filter_map(|item|
                    Some(Path::new(&item.path).parent()?.to_string_lossy().to_string())).collect();
                self.update_scroll(0.0);
                return self.update(Message::LoadDir);
            }
            Message::LoadDir => {
                self.clicktimer = ClickTimer::default();
                self.view_image = (0, Preview::None);
                self.last_clicked.new = false;
                self.update_scroll(0.0);
                self.pathbar = match &self.save_filename {
                    Some(fname) => Path::new(&self.dirs[0]).join(fname).to_string_lossy().to_string(),
                    None => self.dirs[0].clone(),
                };
                self.load_dir();
                self.show_goto = false;
                self.search_running = false;
                self.recurse_state = RecState::Stop;
                if let Some(ru) = self.recurse_updater.as_ref() {
                    if matches!(ru.send(RecMsg::NewNav(self.dirs.clone(), self.nav_id)), Err(_)) {
                        self.recurse_updater = None;
                    }
                }
                let _ = self.update(Message::Sort(self.conf.sort_by));
                // After Goto, select the previously selected files in the new directory
                let goto_indices: Vec<usize> = self.goto_paths.iter().filter_map(|path|
                    self.items.iter().position(|item| item.path == *path)).collect();
                for ii in goto_indices {
                    self.click_item(ii, false, false, false);
                }
                self.goto_paths.clear();
                let mut cmds = vec![scrollable::snap_to(self.scroll_id.clone(), scrollable::RelativeOffset::START)];
                if self.conf.saving() {
                    cmds.push(text_input::focus(self.filepath_id.clone()));
                    let mut extlen = Path::new(self.pathbar.as_str()).extension().map_or(0, |s|s.len());
                    let pathlen = self.pathbar.chars().count();
                    if extlen > 0 && pathlen > extlen+1 { extlen += 1; }
                    cmds.push(text_input::move_cursor_to(self.filepath_id.clone(), pathlen-extlen));
                } else {
                    cmds.push(text_input::focus(self.search_id.clone()));
                }
                return Command::batch(cmds);
            },
            Message::DownDir => {
                if let Some(dirs) = self.dir_history.pop() {
                    self.dirs = dirs;
                    self.update_scroll(0.0);
                    return self.update(Message::LoadDir);
                }
            },
            Message::UpDir => {
                let dirs = mem::take(&mut self.dirs);
                self.dirs = dirs.iter().map(|dir| {
                    let path = Path::new(dir.as_str());
                    match path.parent() {
                        Some(par) => par.as_os_str().to_str().unwrap_or(dir.as_str()).to_string(),
                        None => dir.clone(),
                    }
                }).unique_by(|s|s.to_owned()).collect();
                self.dir_history.push(dirs);
                return self.update(Message::LoadDir);
            },
            Message::Rename => {
                if self.new_path.basename.is_empty() {
                    return Command::none()
                }
                let mut renamed = false;
                if let Some(ref mut item) = self.items.iter_mut().find(|i|i.sel) {
                    match OsCmd::new("mv").arg(&item.path).arg(&self.new_path.full_path).output() {
                        Ok(output) if output.status.success() => {
                            self.clicktimer.forget(&item.path);
                            (item.label, item.hidden) = make_label(&self.new_path.full_path);
                            item.path = mem::take(&mut self.new_path.full_path);
                            item.thumb_loading = false;
                            renamed = true;
                        },
                        Err(e) => {
                            let err = format!("Error renaming {} to {}: {}", item.path, self.new_path.basename, e);
                            eprintln!("{}", err);
                            self.modal = FModal::Error(err);
                        },
                        _ => {
                            let err = format!("Error renaming {} to {}", item.path, self.new_path.basename);
                            eprintln!("{}", err);
                            self.modal = FModal::Error(err);
                        },
                    }
                }
                self.new_path.reset();
                match self.modal {
                    FModal::Error(_) => {},
                    _ => self.modal = FModal::None,
                }
                if renamed {
                    self.update_searcher_items();
                    self.request_search();
                    return self.update(Message::LoadThumbs);
                }
            }
            Message::NewDir(confirmed) => if confirmed {
                    let path = Path::new(&self.dirs[0]).join(&self.new_path.basename);
                    if let Err(e) = std::fs::create_dir_all(&path) {
                        let msg = format!("Error creating directory: {:?}", e);
                        self.modal = FModal::Error(msg);
                    } else {
                        self.modal = FModal::None;
                    }
                } else {
                    self.new_path.reset();
                    self.modal = FModal::NewDir;
                    return text_input::focus(self.new_dir_id.clone());
                },
            Message::NewPathInput(path) => self.new_path.update(path),
            Message::CloseModal => self.modal = FModal::None,
            Message::MiddleClick(path) => {
                if let Some(iidx) = self.visible_item_by_path(&path) {
                    self.click_item(iidx, false, true, false);
                }
            },
            Message::LeftPreClick(path) => self.clicktimer.preclick(path),
            Message::LeftClick(path, always_valid) => {
                let Some(iidx) = self.visible_item_by_path(&path) else {
                    self.clicktimer.preclicked = None;
                    return Command::none();
                };
                match self.clicktimer.click(path, always_valid) {
                    ClickType::Single => self.click_item(iidx, self.shift_pressed, self.ctrl_pressed, iidx == self.view_image.0),
                    ClickType::Double => {
                        self.items.iter_mut().for_each(|item| item.sel = false);
                        self.items[iidx].sel = true;
                        self.pathbar = self.items[iidx].path.clone();
                        self.enable_sel_button = true;
                        return self.update(Message::Select(SelType::Click));
                    },
                    ClickType::Pass => {},
                }
                return text_input::focus(self.unfocus_id.clone());
            },
            Message::RightClick(path) => {
                if let Some(path) = path {
                    let Some(iidx) = self.visible_item_by_path(&path) else {
                        return Command::none();
                    };
                    let item = &self.items[iidx];
                    if item.ftype == FType::Image {
                        self.view_image = (item.items_idx, item.preview());
                        self.click_item(iidx, false, false, true);
                    } else {
                        self.click_item(iidx, true, false, false);
                    }
                } else {
                    self.view_image = (0, Preview::None);
                    return scrollable::scroll_to(self.scroll_id.clone(), self.scroll_offset);
                }
                return text_input::focus(self.unfocus_id.clone());
            },
            Message::NextImage(step) => {
                match self.view_image.1 {
                    Preview::None => {},
                    _ => {
                        // The previewed item may no longer exist (e.g. deleted
                        // externally); bail out instead of indexing out of bounds.
                        if self.view_image.0 >= self.items.len() {
                            self.view_image = (0, Preview::None);
                            return Command::none();
                        }
                        let mut didx = self.itod(self.view_image.0) as i64;
                        if self.displayed.is_empty() {
                            return Command::none();
                        }
                        while (step<0 && didx>0) || (step>0 && didx<((self.displayed.len()-1) as i64)) {
                            didx = (didx as i64) + step;
                            if didx<0 || didx as usize>=self.displayed.len() {
                                return Command::none();
                            }
                            let di = didx as usize;
                            let ii = self.dtoi(di);
                            if self.items[ii].ftype == FType::Image {
                                match self.items[ii].preview() {
                                    Preview::None => {},
                                    pv => {
                                        self.view_image = (ii, pv);
                                        self.click_item(ii, false, false, true);
                                        return Command::none();
                                    },
                                }
                            }
                        }
                    },
                }
            },
            Message::OverWriteOK => {
                println!("{}", self.pathbar);
                self.exit();
            },
            Message::Select(seltype) => {
                if self.conf.saving() {
                    if !self.pathbar.is_empty() {
                        let result = Path::new(&self.pathbar);
                        if result.is_file() {
                            self.modal = FModal::OverWrite;
                        } else if result.is_dir() {
                            self.dir_history.push(mem::take(&mut self.dirs));
                            self.dirs = vec![self.pathbar.clone()];
                            self.update_scroll(0.0);
                            return self.update(Message::LoadDir);
                        } else {
                            println!("{}", self.pathbar);
                            self.exit();
                        }
                    }
                } else if self.conf.dir() {
                    let selected_dirs: Vec<String> = match seltype {
                        SelType::TxtEntr => vec![self.pathbar.clone()],
                        _ => self.items.iter().filter(|item| item.sel && item.isdir())
                            .map(|item| item.path.clone()).collect(),
                    };
                    if selected_dirs.is_empty() {
                        // No dirs selected — fall back to pathbar (navigate or print parent)
                        let sel = Path::new(&self.pathbar);
                        if sel.is_dir() {
                            if seltype == SelType::Click {
                                self.dirs = vec![self.pathbar.clone()];
                                return self.update(Message::LoadDir);
                            } else {
                                println!("{}", self.pathbar);
                                self.exit();
                            }
                        }
                    } else if seltype == SelType::Click && selected_dirs.len() == 1 {
                        // Single-click navigates into the dir
                        self.dirs = vec![selected_dirs[0].clone()];
                        return self.update(Message::LoadDir);
                    } else {
                        // Print all selected dirs (button press or multi-select)
                        println!("{}", selected_dirs.join("\n"));
                        self.exit();
                    }
                } else {
                    let pb =  FItem::new(PathBuf::from(&self.pathbar), self.nav_id);
                    let sels: Vec<&FItem> = match seltype {
                        SelType::TxtEntr => vec![&pb],
                        _ => self.items.iter().filter(|item| item.sel ).collect(),
                    };
                    if sels.len() != 0 {
                        match sels[0].ftype {
                            FType::Dir => {
                                if self.conf.dir() && sels.len() == 1 && seltype == SelType::Button {
                                    println!("{}", sels[0].path);
                                    self.exit();
                                } else {
                                    self.dirs = sels.iter().filter_map(|item| match item.ftype {
                                        FType::Dir => Some(item.path.clone()), _ => None}).collect();
                                    return self.update(Message::LoadDir);
                                }
                            },
                            FType::NotExist => {},
                            _ => {
                                println!("{}", sels.iter().map(|item|item.path.as_str()).join("\n"));
                                self.exit();
                            }
                        }
                    }
                }
            },
            Message::Cancel => {
                self.conf.update(false);
                process::exit(0);
            },
        }
        Command::none()
    }

    fn scale_factor(self: &Self) -> f64 {
        self.conf.dpi_scale
    }

    fn subscription(&self) -> iced::Subscription<Self::Message> {
        let mut state = SubState::Starting;
        let items = subscription::channel("", 100, |mut messager| async move {
            loop {
                match &mut state {
                    SubState::Starting => {
                        let (fi_sender, fi_reciever) = unbounded_channel::<FItem>();
                        let (ino_sender, ino_receiver) = unbounded_channel::<Inochan>();
                        let (search_sender, search_receiver) = unbounded_channel::<SearchEvent>();
                        let (rec_sender, rec_receiver) = unbounded_channel::<RecMsg>();
                        let _ = messager.send(Message::Init((fi_sender, ino_sender, search_sender, rec_sender))).await;
                        state = SubState::Ready((fi_reciever,ino_receiver,search_receiver, rec_receiver));
                    }
                    SubState::Ready((thumb_recv, ino_recv, search_recv, rec_recv)) => {
                        tokio::select! {
                            more = rec_recv.recv() => {
                                if let Some(msg) = more {
                                    match msg {
                                        RecMsg::NextItems(items, nav_id) => {
                                            let _ = messager.send(Message::NextRecurse(items, nav_id)).await;
                                        }
                                        RecMsg::Done(_nav_id) => {
                                            let _ = messager.send(Message::RecurseDone).await;
                                        }
                                        _ => {}
                                    }
                                }
                            },
                            res = search_recv.recv() => {
                                if let Some(search_event) = res {
                                    let _ = messager.send(Message::SearchResult(Box::new(search_event))).await;
                                }
                            },
                            item = thumb_recv.recv() => {
                                if let Some(item) = item {
                                    let _ = messager.send(Message::NextItem(item)).await;
                                }
                            },
                            evt = ino_recv.recv() => {
                                match evt {
                                    Some(Inochan::Delete(file)) => { let _ = messager.send(Message::InoDelete(file)).await; },
                                    Some(Inochan::Create(file)) => { let _ = messager.send(Message::InoCreate(file)).await; },
                                    _ => {},
                                }
                            }
                        }
                    },
                }
            }
        });
        let events = event::listen_with(|evt, stat| {
            if stat == Status::Ignored {
                match evt {
                    Mouse(ButtonPressed(Back)) => Some(Message::UpDir),
                    Mouse(ButtonPressed(Forward)) => Some(Message::DownDir),
                    Mouse(WheelScrolled{ delta: ScrollDelta::Lines{ y, ..}}) => Some(Message::NextImage(if y<0.0 {1} else {-1})),
                    Keyboard(KeyPressed{ key: Key::Named(Enter), .. }) => Some(Message::Select(SelType::Click)),
                    Keyboard(KeyPressed{ key: Key::Named(Shift), .. }) => Some(Message::Shift(true)),
                    Keyboard(KeyReleased{ key: Key::Named(Shift), .. }) => Some(Message::Shift(false)),
                    Keyboard(KeyPressed{ key: Key::Named(Control), .. }) => Some(Message::Ctrl(true)),
                    Keyboard(KeyReleased{ key: Key::Named(Control), .. }) => Some(Message::Ctrl(false)),
                    Keyboard(KeyPressed{ key: Key::Named(ArrowUp), .. }) => Some(Message::ArrowKey(ArrowUp)),
                    Keyboard(KeyPressed{ key: Key::Named(ArrowDown), .. }) => Some(Message::ArrowKey(ArrowDown)),
                    Keyboard(KeyPressed{ key: Key::Named(ArrowLeft), .. }) => Some(Message::ArrowKey(ArrowLeft)),
                    Keyboard(KeyPressed{ key: Key::Named(ArrowRight), .. }) => Some(Message::ArrowKey(ArrowRight)),
                    Keyboard(KeyPressed{ key: Key::Named(Backspace), .. }) => Some(Message::UpDir),
                    Keyboard(KeyPressed{ key: Key::Named(Delete), .. }) => Some(Message::Delete),
                    Keyboard(KeyPressed{ key: Key::Named(PageUp), .. }) => Some(Message::PageUp),
                    Keyboard(KeyPressed{ key: Key::Named(PageDown), .. }) => Some(Message::PageDown),
                    Keyboard(KeyPressed{ key: Key::Named(Tab), modifiers: iced::keyboard::Modifiers::SHIFT, .. }) => Some(Message::CycleBookmarkBack),
                    Keyboard(KeyPressed{ key: Key::Named(Tab), .. }) => Some(Message::CycleBookmark),
                    Keyboard(KeyPressed{ key: Key::Named(Space), .. }) => Some(Message::Spacebar),
                    Keyboard(KeyPressed{ key: Key::Character(ref c), .. }) if c == "h" => Some(Message::ArrowKey(ArrowLeft)),
                    Keyboard(KeyPressed{ key: Key::Character(ref c), .. }) if c == "j" => Some(Message::ArrowKey(ArrowDown)),
                    Keyboard(KeyPressed{ key: Key::Character(ref c), .. }) if c == "k" => Some(Message::ArrowKey(ArrowUp)),
                    Keyboard(KeyPressed{ key: Key::Character(ref c), .. }) if c == "l" => Some(Message::ArrowKey(ArrowRight)),
                    Keyboard(KeyPressed{ key: Key::Character(ref c), .. }) if c == "v" => Some(Message::ChangeView),
                    Keyboard(KeyPressed{ key: Key::Character(ref c), .. }) if c == "i" => Some(Message::FocusFilepath),
                    Keyboard(KeyPressed{ key: Key::Character(ref c), .. }) if c == "n" => Some(Message::NewDir(false)),
                    Keyboard(KeyPressed{ key: Key::Character(ref c), .. }) if c == "t" => Some(Message::RunCmd(5)),
                    Keyboard(KeyPressed{ key: Key::Character(ref c), .. }) if c == "y" => Some(Message::RunCmd(3)),
                    Keyboard(KeyPressed{ key: Key::Character(ref c), .. }) if c == "p" => Some(Message::RunCmd(4)),
                    Keyboard(KeyPressed{ key: Key::Character(ref c), .. }) if c == "s" || c == "/" => Some(Message::FocusSearch),
                    Keyboard(KeyPressed{ key: Key::Character(ref c), .. }) if c == "1" => Some(Message::Sort(1)),
                    Keyboard(KeyPressed{ key: Key::Character(ref c), .. }) if c == "2" => Some(Message::Sort(2)),
                    Keyboard(KeyPressed{ key: Key::Character(ref c), .. }) if c == "3" => Some(Message::Sort(3)),
                    Keyboard(KeyPressed{ key: Key::Character(ref c), .. }) if c == "4" => Some(Message::Sort(4)),
                    Keyboard(KeyPressed{ key: Key::Character(ref c), .. }) if c == "r" => Some(Message::RunCmd(1)),
                    Keyboard(KeyPressed{ key: Key::Character(ref c), .. }) if c == "q" => Some(Message::Cancel),
                    _ => None,
                }
            } else { None }
        });
        subscription::Subscription::batch(vec![items, events/*, native*/])
    }

    fn view(&self) -> iced::Element<'_, Self::Message> {
        responsive(|size| {
            let view_menu = |items| Menu::new(items).max_width(180.0).offset(15.0).spacing(3.0);
            let cmd_list = self.conf.cmds.iter().enumerate().map(
                |(i,cmd)|{
                    if self.clipboard_paths.is_empty() && cmd.label == "Paste" {
                        Item::new(Button::new(container(text(cmd.label.as_str()).width(Length::Fill)
                                    .horizontal_alignment(alignment::Horizontal::Center)))
                            .padding(1.0)
                            .style(style::top_but_theme()))
                    } else {
                        Item::new(menu_button(cmd.label.as_str(), Message::RunCmd(i)))
                    }
                }).collect();
            let (sidebar, sidebar_width) = if self.conf.show_sidebar {
                let font = self.font;
                (Some(self.conf.bookmarks.iter().enumerate().fold(column![], |col,(i,bm)| {
                        let mut txt = Text::new(bm.label.as_str())
                            .size(15.0)
                            .horizontal_alignment(alignment::Horizontal::Center)
                            .width(Length::Fill);
                        if let Some(f) = font { txt = txt.font(f); }
                        let bm_button = container(Button::new(
                                    container(txt)
                                    .padding(-3.0)
                                    .id(bm.id.clone()))
                                 .style(style::side_but_theme())
                                 .on_press(Message::LoadBookmark(i)));
                        let ctx_menu = ContextMenu::new(bm_button, move || {
                            column![
                                Button::new(Text::new("Delete"))
                                    .on_press(Message::DeleteBookmark(i))
                                    .width(Length::Fill)
                                    .style(style::top_but_theme()),
                                Button::new(Text::new("Edit"))
                                    .on_press(Message::EditBookmark(i))
                                    .width(Length::Fill)
                                    .style(style::top_but_theme()),
                            ].width(Length::Fixed(100.0)).into()
                        });
                        col.push(ctx_menu)
                    }).push(container(vertical_space()).height(Length::Fill).width(Length::Fill)
                            .id(CId::new("bookmarks"))).width(Length::Fixed(120.0))), 140.0)
            } else { (None, 10.0) };
            // Auto-switch to icon view if image count meets threshold
            let icon_view = self.conf.icon_view ||
                if let Some(threshold) = self.conf.auto_icon_threshold {
                    threshold == 0 || self.displayed.iter()
                        .filter_map(|&idx| self.items.get(idx))
                        .filter(|item| { matches!(item.ftype, FType::Image | FType::PdfEpub) })
                        .nth(threshold - 1).is_some()
                } else {
                    false
                };
            let mut clicked_offscreen = false;
            let mut ps = self.pos_state.borrow_mut();
            ps.max_cols = if icon_view {
                ((size.width-sidebar_width) / (self.conf.thumb_size+2.0)).max(1.0) as usize
            } else { 1 };
            let content: iced::Element<'_, Self::Message> = match &self.view_image.1 {
                Preview::Svg(handle) => {
                    let pvpath = self.preview_path();
                    mouse_area(container(svg(handle.clone())
                                        .width(Length::Fill)
                                        .height(Length::Fill))
                                   .align_x(alignment::Horizontal::Center)
                                   .align_y(alignment::Vertical::Center)
                                   .width(Length::Fill).height(Length::Fill))
                        .on_right_press(Message::RightClick(None))
                        .on_release(Message::LeftClick(pvpath, true))
                        .into()
                },
                Preview::Image(handle) => {
                    let pvpath = self.preview_path();
                    mouse_area(container(image(handle.clone())
                                        .width(Length::Fill)
                                        .height(Length::Fill))
                                   .align_x(alignment::Horizontal::Center)
                                   .align_y(alignment::Vertical::Center)
                                   .width(Length::Fill).height(Length::Fill))
                        .on_right_press(Message::RightClick(None))
                        .on_release(Message::LeftClick(pvpath, true))
                        .into()
                },
                Preview::Gif(frames) => {
                    let pvpath = self.preview_path();
                    mouse_area(container(gif(&frames)
                                        .width(Length::Fill)
                                        .height(Length::Fill))
                                   .align_x(alignment::Horizontal::Center)
                                   .align_y(alignment::Vertical::Center)
                                   .width(Length::Fill).height(Length::Fill))
                        .on_right_press(Message::RightClick(None))
                        .on_release(Message::LeftClick(pvpath, true))
                        .into()
                },
                Preview::None => {
                    if icon_view {
                        let thumb_width = (size.width-sidebar_width) / ps.max_cols as f32;
                        let num_rows = self.num_rows(ps.max_cols);
                        let top = self.scroll_offset.y - self.conf.thumb_size*1.1;
                        let bot = self.scroll_offset.y + self.content_height;
                        let mut rs = self.row_sizes.borrow_mut();
                        let mut rows = Column::new();
                        rs.checkcols(ps.max_cols);
                        if rs.rows.len() < num_rows {
                            rs.rows.resize_with(num_rows, Rowsize::default);
                        }
                        let first_idx = match rs.rows.iter().take_while(|r|r.ready).find_position(|r|r.pos > top) {
                            Some((i,r)) => {
                                rows = rows.push(vertical_space().height(r.pos));
                                i
                            },
                            None => 0,
                        };
                        let mut next_ready = true;
                        let mut send_max = 20;
                        let mut clicked_onscreen = false;
                        for i in first_idx..num_rows {
                            let cur_row = &rs.rows[i];
                            let past_bot = cur_row.pos > bot;
                            if num_rows <= rs.num_ready && past_bot {
                                let last_pos = rs.rows.last().unwrap().end_pos;
                                rows = rows.push(vertical_space().height(last_pos - cur_row.pos));
                                break;
                            }
                            let mut row_all_ready = next_ready;
                            let mut row_none_ready = true;
                            if past_bot {
                                rows = rows.push(vertical_space().height(cur_row.end_pos - cur_row.pos));
                            } else {
                                let start = i * ps.max_cols;
                                let mut row = Row::new().width(Length::Fill);
                                for j in 0..ps.max_cols {
                                    let idx = start + j;
                                    if idx < self.displayed.len() {
                                        let item = &self.items[self.dtoi(idx)];
                                        row_all_ready &= item.thumb_handle != None;
                                        row_none_ready &= item.thumb_handle == None;
                                        let (clicked, display) = item.display_thumb(&self.last_clicked, thumb_width, self.font);
                                        clicked_onscreen |= clicked;
                                        row = row.push(display);
                                    }
                                }
                                if row_all_ready && i == rs.next_send && send_max > 0 {
                                    send_max -= 1;
                                    let counter = rs.view_counter;
                                    rows = rows.push(wrapper::locator(row).send_info(move|a,b|Message::PositionInfo(Pos::Row(counter, i),a,b), true));
                                    rs.next_send += 1;
                                } else {
                                    rows = rows.push(row);
                                }
                                if row_none_ready {
                                    break;
                                }
                            }

                            next_ready = row_all_ready;
                        }
                        clicked_offscreen = self.last_clicked.new && !clicked_onscreen;
                        Scrollable::new(rows)
                            .width(Length::Fill)
                            .height(Length::Fill)
                            .on_scroll(Message::Scrolled)
                            .direction(Direction::Vertical(Properties::new()))
                            .id(self.scroll_id.clone()).into()
                    } else {
                        // list view
                        let mut rows = Column::new();
                        let mut clicked_onscreen = false;
                        let num_total = self.displayed.len();
                        let top = self.scroll_offset.y - ROW_HEIGHT*1.1;
                        let bot = self.scroll_offset.y + self.content_height;
                        let first_idx = (top / ROW_HEIGHT).floor().max(0.0) as usize;
                        let last_idx = (bot / ROW_HEIGHT).ceil().min((num_total.max(1) - 1) as f32) as usize;
                        if first_idx > 0 {
                            rows = rows.push(vertical_space().height(ROW_HEIGHT * first_idx as f32));
                        }
                        if num_total > 0 {
                            for i in first_idx..last_idx+1 {
                                let item = &self.items[self.dtoi(i)];
                                let (clicked, displayed) = item.display_row(&self.last_clicked, self.font);
                                clicked_onscreen |= clicked;
                                rows = rows.push(displayed);
                            }
                        }
                        if last_idx+1 < num_total {
                            rows = rows.push(vertical_space().height(ROW_HEIGHT * (num_total-1-last_idx) as f32));
                        }
                        clicked_offscreen = self.last_clicked.new && !clicked_onscreen;
                        Scrollable::new(rows)
                            .width(Length::Fill)
                            .height(Length::Fill)
                            .on_scroll(Message::Scrolled)
                            .direction(Direction::Vertical(Properties::new()))
                            .id(self.scroll_id.clone()).into()
                    }
                },
            };
            let count = Text::new(format!("  {} items", self.displayed.len()));
            let ctrlbar = column![
                row![
                    match (&self.last_clicked.size, self.show_goto) {
                        (Some(size), true) => row![Text::new(size),count, horizontal_space(), top_icon(self.icons.goto.clone(), Message::Goto)],
                        (Some(size), false) => row![Text::new(size),count, horizontal_space()],
                        (None, true) => row![count, horizontal_space(), top_icon(self.icons.goto.clone(), Message::Goto)],
                        (None, false) => row![count, horizontal_space()]
                    },
                    if self.search_running || matches!(self.recurse_state, RecState::Run) {
                        Element::from(Spinner::new().width(16).height(16).circle_radius(1.5))
                    } else {
                        Element::from(horizontal_space().width(16))
                    },
                    menu_bar![
                        (top_icon(self.icons.cmds.clone(), Message::Dummy), 
                            view_menu(cmd_list))
                        (top_icon(self.icons.settings.clone(), Message::StartDiscovery),
                            view_menu(self.build_settings_menu()))
                    ].spacing(1.0),
                    top_icon(self.icons.newdir.clone(), Message::NewDir(false)),
                    top_icon(self.icons.updir.clone(), Message::UpDir),
                    top_button("Cancel", 100.0, Message::Cancel),
                    if self.enable_sel_button {
                        top_button(&self.select_button, 100.0, Message::Select(SelType::Button))
                    } else {
                        top_button_off(&self.select_button, 100.0)
                    }
                ].spacing(1).height(31.0),
                row![
                {
                    let mut input: TextInput<'_, Message, iced::Theme, iced::Renderer> = TextInput::new("directory or file path", self.pathbar.as_str())
                        .on_input(Message::PathTxtInput)
                        .on_paste(Message::PathTxtInput)
                        .on_submit(Message::Select(SelType::TxtEntr))
                        .width(Length::FillPortion(8))
                        .padding(2.0)
                        .id(self.filepath_id.clone());
                    if let Some(f) = self.font { input = input.font(f); }
                    Element::from(input)
                },
                {
                    let mut input: TextInput<'_, Message, iced::Theme, iced::Renderer> = TextInput::new("search", self.searchbar.as_str())
                        .on_input(Message::SearchTxtInput)
                        .on_paste(Message::SearchTxtInput)
                        .width(Length::FillPortion(2))
                        .padding(2.0)
                        .id(self.search_id.clone());
                    if let Some(f) = self.font { input = input.font(f); }
                    Element::from(input)
                },
                Button::new("X").on_press(Message::SearchTxtInput("".to_string())).style(style::flat_but_theme())
                    .padding(Padding::from([2.0, 5.0]))
                ]
            ].align_items(iced::Alignment::End).width(Length::Fill);
            let send = clicked_offscreen || ps.total_width != size.width || ps.total_height != size.height || self.content_height == 0.0;
            let mainview = column![
                ctrlbar,
                    {
                        let mut r = Row::new();
                        if let Some(sb) = sidebar { r = r.push(sb); }
                        let content_with_locator = wrapper::locator(content).send_info(move|a,b|Message::PositionInfo(
                               Pos::Content(clicked_offscreen),a,b), send);
                        r = r.push(content_with_locator);
                        // Show theme pane on the right if enabled
                        if self.show_theme_pane {
                            r = r.push(container(self.build_theme_pane()).width(Length::Fixed(250.0)));
                        } else if !icon_view && self.items.iter().any(|item| item.sel) {
                            // In list mode, show preview pane only when files are selected
                            r = r.push(container(self.build_preview_pane()).width(Length::Fixed(250.0)));
                        }
                        r
                    }
            ];
            ps.total_width = size.width;
            ps.total_height = size.height;
            match self.modal {
                FModal::None => mainview.into(),
                FModal::EditBookmark(i) => modal(mainview, Some(Card::new(
                        Text::new("Edit bookmark"),
                        column![
                            Text::new("Label:"),
                            TextInput::new(&self.conf.bookmarks[i].label, self.new_bm_label.as_str())
                                .on_input(Message::NewBmLabelInput)
                                .on_submit(Message::UpdateBookmark(i))
                                .on_paste(Message::NewBmLabelInput),
                            Text::new("Directory path:"),
                            TextInput::new(&self.conf.bookmarks[i].path, self.new_bm_path.as_str())
                                .on_input(Message::NewBmPathInput)
                                .on_submit(Message::UpdateBookmark(i))
                                .on_paste(Message::NewBmPathInput),
                            row![
                                Button::new("Update").on_press(Message::UpdateBookmark(i)).style(style::top_but_theme()),
                                Button::new("Delete").on_press(Message::DeleteBookmark(i)).style(style::top_but_theme()),
                                Button::new("Cancel").on_press(Message::CloseModal).style(style::top_but_theme()),
                            ].spacing(5.0)
                        ]
                        ).max_width(500.0)
                        .on_close(Message::CloseModal))
                    )
                    .backdrop(Message::CloseModal)
                    .on_esc(Message::CloseModal)
                    .align_y(alignment::Vertical::Center)
                    .into(),
                FModal::Rename(ref filename) => modal(mainview, Some(Card::new(
                        Text::new("Rename File"),
                        column![
                            TextInput::new(filename, &self.new_path.basename)
                                .id(self.rename_id.clone())
                                .on_input(Message::NewPathInput)
                                .on_submit(Message::Rename)
                                .on_paste(Message::NewPathInput),
                            row![
                                Button::new("Rename").on_press(Message::Rename).style(style::top_but_theme()),
                                Button::new("Cancel").on_press(Message::CloseModal).style(style::top_but_theme()),
                            ].spacing(5.0)
                        ]
                        ).max_width(500.0)
                        .on_close(Message::CloseModal))
                    )
                    .backdrop(Message::CloseModal)
                    .on_esc(Message::CloseModal)
                    .align_y(alignment::Vertical::Center)
                    .into(),
                FModal::Error(ref msg) => modal(mainview, Some(Card::new(
                            Text::new("Error"), text(msg)).max_width(500.0))
                    )
                    .backdrop(Message::CloseModal)
                    .on_esc(Message::CloseModal)
                    .align_y(alignment::Vertical::Center)
                    .into(),
                FModal::OverWrite => modal(mainview, Some(Card::new(
                        Text::new("File exists. Overwrite?"),
                        row![
                            Button::new("Overwrite").on_press(Message::OverWriteOK),
                            Button::new("Cancel").on_press(Message::CloseModal),
                        ].spacing(5.0)).max_width(500.0))
                    )
                    .backdrop(Message::CloseModal)
                    .on_esc(Message::CloseModal)
                    .align_y(alignment::Vertical::Center)
                    .into(),
                FModal::NewDir => modal(mainview, Some(Card::new(
                        Text::new("Enter new directory name"),
                        column![
                            TextInput::new("Untitled", self.new_path.basename.as_str())
                                .id(self.new_dir_id.clone())
                                .on_input(Message::NewPathInput)
                                .on_submit(Message::NewDir(true))
                                .on_paste(Message::NewPathInput),
                            row![
                                Button::new("Create").on_press(Message::NewDir(true)).style(style::top_but_theme()),
                                Button::new("Cancel").on_press(Message::CloseModal).style(style::top_but_theme()),
                            ].spacing(5.0)
                        ]
                        ).max_width(500.0)
                        .on_close(Message::CloseModal))
                    )
                    .backdrop(Message::CloseModal)
                    .on_esc(Message::CloseModal)
                    .align_y(alignment::Vertical::Center)
                    .into(),
                FModal::CommandConfirm(ref label) => modal(mainview, Some(Card::new(
                        Text::new(format!("Run \"{}\"?" , label)),
                        row![
                            Button::new("Run").on_press(Message::CommandConfirmOK),
                            Button::new("Cancel").on_press(Message::CloseModal),
                        ].spacing(5.0)).max_width(500.0))
                    )
                    .backdrop(Message::CloseModal)
                    .on_esc(Message::CloseModal)
                    .align_y(alignment::Vertical::Center)
                    .into(),
                FModal::DeleteConfirm(ref paths) => modal(mainview, Some(Card::new(
                        Text::new(format!("Delete {} file{}?", paths.len(), if paths.len() == 1 { "" } else { "s" })),
                        row![
                            Button::new("Delete").on_press(Message::DeleteConfirmOK),
                            Button::new("Cancel").on_press(Message::CloseModal),
                        ].spacing(5.0)).max_width(500.0))
                    )
                    .backdrop(Message::CloseModal)
                    .on_esc(Message::CloseModal)
                    .align_y(alignment::Vertical::Center)
                    .into(),
            }
        }).into()
    }
}

impl NewPath {
    fn reset(&mut self) {
        self.full_path.clear();
        self.basename.clear();
    }

    fn update(&mut self, input: String) {
        self.basename = input;
        if !self.full_path.is_empty() {
            self.full_path = Path::new(&self.full_path).parent().unwrap()
                .join(&self.basename).to_string_lossy().to_string();
        }
    }
}

fn menu_button(txt: &str, msg: Message) -> Element<'static, Message> {
    Button::new(container(text(txt)
                .width(Length::Fill)
                .horizontal_alignment(alignment::Horizontal::Center)))
        .style(style::top_but_theme())
        .padding(1.0)
        .on_press(msg).into()
}

/// Create a checkbox for toggling settings in the menu.
fn menu_button_checkbox(txt: &str, checked: bool, msg: Message) -> Element<'static, Message> {
    Checkbox::new(txt, checked)
        .on_toggle(move |_| msg.clone())
        .width(Length::Fill)
        .into()
}

/// Create a theme selection button with a visual indicator for the selected theme.
fn theme_button(selected: bool, theme_name: &str) -> Element<'static, Message> {
    let label = format!("  {}", theme_name);
    Button::new(container(text(&label)
                .width(Length::Fill)
                .horizontal_alignment(alignment::Horizontal::Center)))
        .style(if selected { style::top_but_theme() } else { style::flat_but_theme() })
        .padding(1.0)
        .on_press(Message::IconThemeSelected(theme_name.to_string())).into()
}
/// Create a font selection button with a visual indicator for the selected font.
fn font_button(txt: &str, selected: bool, font_name: &str) -> Element<'static, Message> {
    let label = if selected {
        format!("  {}", txt)
    } else {
        format!("   {}", txt)
    };
    Button::new(container(text(&label)
                .width(Length::Fill)
                .horizontal_alignment(alignment::Horizontal::Center)))
        .style(if selected { style::top_but_theme() } else { style::flat_but_theme() })
        .padding(1.0)
        .on_press(Message::FontSelected(font_name.to_string())).into()
}
fn top_button(txt: &str, size: f32, msg: Message) -> Element<'static, Message> {
    Button::new(text(txt)
                .width(size)
                .horizontal_alignment(alignment::Horizontal::Center))
        .style(style::top_but_theme())
        .on_press(msg).into()
}
fn top_button_off(txt: &str, size: f32) -> Element<'static, Message> {
    Button::new(text(txt)
                .width(size)
                .horizontal_alignment(alignment::Horizontal::Center))
        .style(style::top_but_theme()).into()
}
fn top_icon(img: svg::Handle, msg: Message) -> Element<'static, Message> {
    Button::new(svg(img)
                .width(40.0))
        .style(style::top_but_theme())
        .on_press(msg).into()
}

fn make_label(path: &str) -> (String, bool) {
    let mut label = path.rsplitn(2,'/').next().unwrap().to_string();
    let hidden = label.starts_with('.');
    let len = label.len();
    if len > 20 {
        let mut line_len = 0;
        let mut split = 0;
        for (i, w) in label.split_word_bound_indices().rev() {
            if line_len + w.len() > 20 {
                if line_len == 0 {
                    split = len - 20.min(len);
                    while  split > 0 && (label.as_bytes()[split] & 0b11000000) == 0b10000000 {
                        split -= 1;
                    }
                }
                break;
            }
            split = i;
            line_len += w.len();
        }
        let len = split;
        line_len = 0;
        let mut start = 0;
        for (i, w) in label[..split].split_word_bound_indices().rev() {
            if line_len + w.len() > 20 {
                if line_len == 0 {
                    start = len - 20.min(len);
                    while  start > 0 && (label.as_bytes()[start] & 0b11000000) == 0b10000000 {
                        start -= 1;
                    }
                }
                break;
            }
            start = i;
            line_len += w.len();
        }
        if start == split {
            label = label[start..].to_string();
        } else {
            label = format!("{}{}\n{}", if start == 0 { "" } else { "..." },
                &label[start..split],
                &label[split..]);
        }
    }
    (label, hidden)
}

impl FItem {

    #[inline]
    fn isdir(self: &Self) -> bool { self.ftype == FType::Dir }

    #[inline]
    fn begin_thumbnail(&mut self, view_id: u64) -> Option<Self> {
        if self.thumb_loading || self.thumb_handle.is_some() {
            return None;
        }
        // Keep the row and its metadata available while decoding.
        self.thumb_loading = true;
        self.view_id = view_id;
        Some(self.clone())
    }

    fn finish_thumbnail(&mut self, result: Self) {
        if self.thumb_loading && self.view_id == result.view_id {
            self.thumb_loading = false;
            let FItemb { thumb_handle, ftype, vid, gif, svg, .. } = *result.0;
            self.thumb_handle = thumb_handle;
            self.ftype = ftype;
            self.vid = vid;
            self.gif = gif;
            self.svg = svg;
        }
    }

    fn display_row(&self, last_clicked: &LastClicked, font: Option<iced::Font>) -> (bool, Element<'static, Message>) {
        let mut row = Row::new();
        let idx = self.items_idx;
        let path = self.path.clone();
        if let Some(h) = &self.thumb_handle {
            let img = image(h.clone()).width(Length::Fixed(25.0));
            row = row.push(img);
        }
        //let shape = if self.unicode { text::Shaping::Advanced } else { text::Shaping::Basic };
        let shape = text::Shaping::Advanced;
        let mut txt = text(self.path.rsplitn(2,'/').next().unwrap()).width(Length::FillPortion(70)).shaping(shape);
        if let Some(f) = font { txt = txt.font(f); }
        row = row.push(container(txt).padding(Padding{ right: 0.0, left: 5.0, top: 0.0, bottom: 0.0 }));
        if !self.isdir() {
            let bytes = self.size as f64;
            let sz = if bytes > 1073741824.0 { format!("{:.2} GB", bytes/1073741824.0 ) }
            else if bytes > 1048576.0 { format!("{:.1} MB", bytes/1048576.0 ) }
            else if bytes > 1024.0 { format!("{:.0} KB", bytes/1024.0 ) }
            else { format!("{:.0} B", bytes) };
            let mut sz_txt = Text::new(sz);
            if let Some(f) = font { sz_txt = sz_txt.font(f); }
            row = row.push(container(sz_txt).padding(Padding{
                right: 15.0, left: 5.0, top: 0.0, bottom: 0.0
            }));
        }
        let systime = std::time::UNIX_EPOCH + Duration::from_secs(self.mtime.abs() as u64);
        let datetime: DateTime<Utc> = systime.into();
        let iso_8601_string = datetime.format("%Y-%m-%d %H:%M:%S").to_string();
        let mut time_txt = Text::new(iso_8601_string);
        if let Some(f) = font { time_txt = time_txt.font(f); }
        row = row.push(container(time_txt).padding(Padding{
            right: 15.0, left: 0.0, top: 0.0, bottom: 0.0
        }));
        let clickable = match (self.isdir(), self.sel) {
            (true, true) => {
                let dr = iced_drop::droppable(row).on_drop(move |point,_| Message::DropBookmark(idx, point));
                mouse_area(container(dr).height(ROW_HEIGHT).width(Length::Fill).style(style::get_sel_theme()))
            },
            (true, false) => {
                let dr = iced_drop::droppable(row).on_drop(move |point,_| Message::DropBookmark(idx, point));
                mouse_area(container(dr).height(ROW_HEIGHT).width(Length::Fill))
            },
            (false, true) => {
                mouse_area(container(row).height(ROW_HEIGHT).width(Length::Fill).style(style::get_sel_theme()))
            },
            (false, false) => {
                mouse_area(container(row).height(ROW_HEIGHT).width(Length::Fill))
            },
        }.on_release(Message::LeftClick(path.clone(), false))
            .on_press(Message::LeftPreClick(path.clone()))
            .on_right_press(Message::RightClick(Some(path.clone())))
            .on_middle_press(Message::MiddleClick(path));
        match (last_clicked.iidx, last_clicked.new) {
            (i, true) if i == idx => {
                (true, wrapper::locator(clickable).send_info(move|a,b|Message::PositionInfo(Pos::Item,a,b), true).into())
            },
            (_,_) => {
                (false, clickable.into())
            },
        }
    }

    fn display_thumb(&self, last_clicked: &LastClicked, thumbsize: f32, font: Option<iced::Font>) -> (bool, Element<'static, Message>) {
        const PAD: f32 = 2.0;
        let mut col = Column::new()
            .align_items(iced::Alignment::Center)
            .width(Length::Fixed(thumbsize-PAD*2.0));
        if let Some(handle) = &self.thumb_handle {
            if let iced::advanced::image::Data::Rgba{width,height,..} = handle.data() {
                let (w,h) = (*width as f32, *height as f32);
                let scale = thumbsize as f32 / w.max(h);
                let w = w * scale;
                let h = h * scale;
                let im = image(handle.clone()).height(h).width(w);
                col = col.push(im);
            }
        }
        let shape = if self.unicode { text::Shaping::Advanced } else { text::Shaping::Basic };
        let mut txt = text(self.label.as_str()).size(13).shaping(shape);
        if let Some(f) = font { txt = txt.font(f); }
        col = col.push(txt);
        let idx = self.items_idx;
        let path = self.path.clone();
        let clickable = match (self.isdir(), self.sel) {
            (true, true) => {
                let dr = iced_drop::droppable(col).on_drop(move |point,_| Message::DropBookmark(idx, point));
                mouse_area(container(dr).style(style::get_sel_theme()).padding(PAD))
            },
            (true, false) => {
                let dr = iced_drop::droppable(col).on_drop(move |point,_| Message::DropBookmark(idx, point));
                mouse_area(container(dr).padding(PAD))
            },
            (false, true) => {
                mouse_area(container(col).style(style::get_sel_theme()).padding(PAD))
            },
            (false, false) => {
                mouse_area(container(col).padding(PAD))
            },
        }.on_release(Message::LeftClick(path.clone(), false))
            .on_press(Message::LeftPreClick(path.clone()))
            .on_right_press(Message::RightClick(Some(path.clone())))
            .on_middle_press(Message::MiddleClick(path));
        match (last_clicked.iidx, last_clicked.new) {
            (i, true) if i == idx => {
                (true, wrapper::locator(clickable).send_info(move|a,b|Message::PositionInfo(Pos::Item,a,b), true).into())
            },
            (_,_) => {
                (false, clickable.into())
            },
        }
    }

    fn preview(self: &Self) -> Preview {
        if self.svg {
            Preview::Svg(svg::Handle::from_path(&self.path))
        } else if self.vid {
            match vid_frame(self.path.as_str(), None, None) {
                None => Preview::None,
                Some(a) => Preview::Image(a),
            }
        } else if self.ftype == FType::Image {
            match std::fs::read(self.path.as_str()) {
                Ok(data) => {
                    if self.gif {
                        match iced_gif::Frames::from_bytes(data) {
                            Ok(f) => return Preview::Gif(f),
                            Err(_) => return Preview::None,
                        };
                    } else {
                        if let Some(img) = Self::load_with_orientation(&data) {
                            let (w,h,rgba) = (img.width(), img.height(), img.into_rgba8());
                            Preview::Image(Handle::from_pixels(w, h, rgba.as_raw().clone()))
                        } else {
                            Preview::None
                        }
                    }
                }
                Err(e) => {
                    eprintln!("Error reading image {}:{}", self.path, e);
                    Preview::None
                },
            }
        } else {
            Preview::None
        }
    }

    fn new(pth: PathBuf, nav_id: u8) -> Self {
        let (ftype, mtime, size) = match pth.metadata() {
            Ok(metadata) => {
                if metadata.is_dir() {
                    (FType::Dir, metadata.modified().unwrap(), 0)
                } else {
                    (FType::Unknown, metadata.modified().unwrap(),
                        metadata.len())
                }
            },
            Err(_) => (FType::NotExist, std::time::SystemTime::now(), 0),

        };
        let msecs = mtime.duration_since(std::time::UNIX_EPOCH).map(|t|t.as_secs() as i64).unwrap_or_else(|e|{
            let diff = e.duration();
            let mut secs = diff.as_secs();
            if diff.subsec_nanos() > 0 {
                secs += 1;
            }
            -(secs as i64)
        });
        let path = pth.to_string_lossy();
        let (label, hidden) = make_label(&path);
        let unicode = label.bytes().any(|c| c & 0b10000000 != 0);
        FItem(Box::new(FItemb {
            path: path.to_string(),
            label,
            ftype,
            items_idx: 0,
            display_idx: usize::MAX,
            thumb_handle: None,
            thumb_loading: false,
            sel: false,
            nav_id,
            view_id: 0,
            mtime: msecs,
            vid: false,
            gif: false,
            svg: false,
            size,
            hidden,
            recursed: false,
            unicode,
        }))
    }

    /// Load an image from memory and apply any EXIF orientation metadata.
    /// Returns the correctly-oriented DynamicImage, or None on failure.
    fn load_with_orientation(buffer: &[u8]) -> Option<img::DynamicImage> {
        use img::ImageDecoder;
        use img::ImageReader;
        // Get format first
        let format = img::guess_format(buffer).ok()?;
        // Load image with ImageReader (this is the actual decode)
        let mut img = ImageReader::new(Cursor::new(buffer))
            .with_guessed_format()
            .ok()?
            .decode()
            .ok()?;
        // For JPEG and TIFF, check for EXIF orientation and apply it.
        if matches!(format, img::ImageFormat::Jpeg) {
            if let Ok(mut decoder) = img::codecs::jpeg::JpegDecoder::new(Cursor::new(buffer)) {
                if let Ok(orientation) = ImageDecoder::orientation(&mut decoder) {
                    if orientation != Orientation::NoTransforms {
                        img.apply_orientation(orientation);
                    }
                }
            }
        } else if matches!(format, img::ImageFormat::Tiff) {
            if let Ok(mut decoder) = img::codecs::tiff::TiffDecoder::new(Cursor::new(buffer)) {
                if let Ok(orientation) = ImageDecoder::orientation(&mut decoder) {
                    if orientation != Orientation::NoTransforms {
                        img.apply_orientation(orientation);
                    }
                }
            }
        }
        Some(img)
    }

    async fn prepare_cached_thumbnail(
            self: &Self,
            path: &str,
            imgtype: ImgType,
            thumbsize: u32,
            icons: Arc<Icons>) -> Option<Handle> {
        let mut hasher = Md5::new();
        let p = Path::new(path);
        let fmetadata = p.metadata().unwrap();
        let fmtime = fmetadata.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let fsize = fmetadata.len();
        let fdir = p.parent().unwrap_or(Path::new(""));
        hasher.update(path.as_bytes());
        hasher.update(fmtime.to_le_bytes());
        hasher.update(fsize.to_le_bytes());
        let cache_path = Path::new(&icons.thumb_dir).join(if imgtype == ImgType::Pdf || imgtype == ImgType::Epub {
            format!("{:x}{}.jpg", hasher.finalize(), thumbsize)
        } else {
            format!("{:x}{}.webp", hasher.finalize(), thumbsize)
        });
        // Read from cache unless --no-cache is set
        if !icons.no_cache {
            let cmtime = match cache_path.metadata() {
                Ok(md) => md.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs(),
                Err(_) => 0,
            };
            if cache_path.is_file() && cmtime >= fmtime {
                let mut file = File::open(&cache_path).await.ok()?;
                let mut buffer = Vec::new();
                file.read_to_end(&mut buffer).await.unwrap_or(0);
                let img = load_from_memory(buffer.as_ref()).ok()?;
                let (w,h,rgba) = (img.width(), img.height(), img.into_rgba8());
                return Some(Handle::from_pixels(w, h, rgba.as_raw().clone()))
            }
        }
        if (imgtype == ImgType::Pdf && !icons.cando_pdf) || (imgtype == ImgType::Epub && !icons.cando_epub) {
            return Some(icons.doc.clone());
        }
        if fdir == Path::new(&icons.thumb_dir) {
            let mut buffer = Vec::new();
            let mut file = File::open(self.path.as_str()).await.ok()?;
            file.read_to_end(&mut buffer).await.unwrap_or(0);
            let img = Self::load_with_orientation(buffer.as_ref())?;
            let thumb = img.thumbnail(thumbsize, thumbsize);
            let (w,h,rgba) = (thumb.width(), thumb.height(), thumb.into_rgba8());
            Some(Handle::from_pixels(w, h, rgba.as_raw().clone()))
        } else if imgtype == ImgType::Vid {
            vid_frame(&path, Some(thumbsize), Some(&cache_path))
        } else if imgtype == ImgType::Epub {
            match OsCmd::new("epub-thumbnailer")
                .arg(self.path.as_str()).arg(&cache_path).arg(format!("{}",thumbsize))
                .output() {
                Ok(_) => {
                    match File::open(&cache_path).await {
                        Ok(mut file) => {
                            let mut buffer = Vec::new();
                            file.read_to_end(&mut buffer).await.unwrap_or(0);
                            let img = load_from_memory(buffer.as_ref()).ok()?;
                            let (w,h,rgba) = (img.width(), img.height(), img.into_rgba8());
                            Some(Handle::from_pixels(w, h, rgba.as_raw().clone()))
                        },
                        Err(_) => None,
                    }
                },
                Err(_) => None,
            }
        } else if imgtype == ImgType::Pdf {
            match OsCmd::new("pdftoppm")
                .arg("-jpeg").arg("-f").arg("1").arg("-singlefile").arg("-scale-to").arg(format!("{}",thumbsize))
                .arg(self.path.as_str()).arg(cache_path.to_string_lossy().trim_end_matches(".jpg"))
                .output() {
                Ok(_) => {
                    match File::open(&cache_path).await {
                        Ok(mut file) => {
                            let mut buffer = Vec::new();
                            file.read_to_end(&mut buffer).await.unwrap_or(0);
                            let img = load_from_memory(buffer.as_ref()).ok()?;
                            let (w,h,rgba) = (img.width(), img.height(), img.into_rgba8());
                            Some(Handle::from_pixels(w, h, rgba.as_raw().clone()))
                        },
                        Err(_) => None,
                    }
                },
                Err(_) => None,
            }
        } else {
            let file = File::open(self.path.as_str()).await;
            match file {
                Ok(mut file) => {
                    let mut buffer = Vec::new();
                    file.read_to_end(&mut buffer).await.unwrap_or(0);
                    if imgtype == ImgType::Svg {
                        let opts = resvg::usvg::Options::default();
                        match resvg::usvg::Tree::from_data(buffer.as_ref(), &opts) {
                            Ok(tree) => {
                                let (w, h) = (tree.size().width(), tree.size().height());
                                let scale = thumbsize as f32 / w.max(h);
                                let w = (w * scale) as u32;
                                let h = (h * scale) as u32;
                                let numpix = w * h * 4;
                                let transforem = tiny_skia::Transform::from_scale(scale, scale);
                                let mut pixels = vec![0; numpix as usize];
                                let mut pixmap = tiny_skia::PixmapMut::from_bytes(&mut pixels, w, h)?;
                                resvg::render(&tree, transforem, &mut pixmap);
                                // Write to cache unless --no-cache
                                if !icons.no_cache {
                                    let encoder = webp::Encoder::from_rgba(pixels.as_ref(), w, h);
                                    let wp = encoder.encode_simple(false, 50.0).ok()?;
                                    std::fs::write(&cache_path, &*wp).ok()?;
                                }
                                Some(Handle::from_pixels(w, h, pixels))
                            },
                            Err(e) => {
                                eprintln!("Error decoding svg {}: {}", self.path, e);
                                None
                            },
                        }
                    } else {
                        let img = Self::load_with_orientation(buffer.as_ref())?;
                        let thumb = img.thumbnail(thumbsize, thumbsize);
                        let (w,h,rgba) = (thumb.width(), thumb.height(), thumb.into_rgba8());
                        // Write to cache unless --no-cache
                        if !icons.no_cache {
                            let encoder = webp::Encoder::from_rgba(rgba.as_ref(), w, h);
                            let wp = encoder.encode_simple(false, 50.0).ok()?;
                            std::fs::write(&cache_path, &*wp).ok()?;
                        }
                        Some(Handle::from_pixels(w, h, rgba.as_raw().clone()))
                    }
                },
                Err(e) => {
                    eprintln!("Error reading {}: {}", self.path, e);
                    None
                },
            }
        }
    }

    async fn load(mut self, chan: USender<FItem>, icons: Arc<Icons>, thumbsize: u32) {
        if self.thumb_handle == None {
            match self.ftype {
                FType::Dir => {
                    self.thumb_handle = Some(icons.folder.clone());
                },
                _ => {
                    let ext = match self.path.rsplitn(2,'.').next() {
                        Some(s) => s.to_lowercase(),
                        None => "".to_string(),
                    };
                    let ext = ext.as_str();

                    // Derive MIME type from extension via mime_guess.
                    let mime_type = mime_guess::from_ext(ext).first_or_octet_stream().to_string();
                    let needs_thumb = theme::mime_needs_thumbnail(&mime_type);
                    let is_audio = theme::mime_is_audio(&mime_type);

                    // 1. Try themed icon lookup for non-thumbnail types.
                    if !needs_thumb && ext != "pdf" && ext != "epub" {
                        if let Some(handle) = icons.lookup_themed_icon(&mime_type, ext, thumbsize) {
                            self.thumb_handle = Some(handle);
                            self.ftype = FType::File;
                            // The receiver is dropped when the app closes; don't panic.
                            let _ = chan.send(self);
                            return;
                        }
                    }

                    // 2. Thumbnail-generating image types
                    if matches!(ext, "svg" | "png" | "jpg" | "jpeg" | "bmp" | "tiff" | "gif" | "webp") {
                        let imgtype = if ext == "svg" { ImgType::Svg } else { ImgType::Norm };
                        self.thumb_handle = self.prepare_cached_thumbnail(self.path.as_str(), imgtype, thumbsize, icons.clone()).await;
                        if let Some(_) = self.thumb_handle {
                            if ext == "svg" { self.svg = true; }
                            if ext == "gif" { self.gif = true; }
                            self.ftype = FType::Image;
                        } else {
                            self.thumb_handle = Some(icons.error.clone());
                            self.ftype = FType::File;
                        }
                    // 3. Video types that use video-rs for frame extraction
                    } else if matches!(ext, "webm" | "mkv" | "mp4" | "m4b" | "av1" | "avi" | "avif" | "flv" | "wmv" | "m4v" | "mpeg" | "mov") {
                        self.thumb_handle = self.prepare_cached_thumbnail(self.path.as_str(), ImgType::Vid, thumbsize, icons.clone()).await;
                        if let Some(_) = self.thumb_handle {
                            self.vid = true;
                            self.ftype = FType::Image;
                        } else {
                            self.thumb_handle = Some(icons.error.clone());
                            self.ftype = FType::File;
                        }
                    // 4. jxl and ico — use video-rs (ffmpeg) for frame extraction
                    } else if matches!(ext, "jxl" | "ico") {
                        self.thumb_handle = self.prepare_cached_thumbnail(self.path.as_str(), ImgType::Vid, thumbsize, icons.clone()).await;
                        if let Some(_) = self.thumb_handle {
                            self.ftype = FType::Image;
                        } else {
                            self.thumb_handle = Some(icons.error.clone());
                            self.ftype = FType::File;
                        }
                    // 5. PDF — themed icon or thumbnail fallback
                    } else if ext == "pdf" {
                        self.thumb_handle = self.prepare_cached_thumbnail(self.path.as_str(), ImgType::Pdf, thumbsize, icons.clone()).await
                            .or(Some(icons.pdf_icon.clone()));
                        self.ftype = if icons.cando_pdf { FType::PdfEpub } else { FType::File };
                    // 6. EPUB — themed icon or thumbnail fallback
                    } else if ext == "epub" {
                        self.thumb_handle = self.prepare_cached_thumbnail(self.path.as_str(), ImgType::Epub, thumbsize, icons.clone()).await
                            .or(Some(icons.epub_icon.clone()));
                        self.ftype = if icons.cando_epub { FType::PdfEpub } else { FType::File };
                    // 7. Audio files (MIME-based or extension bucket)
                    } else if is_audio || matches!(theme::bucket_for_ext(ext), Some(theme::GenericBucket::Audio)) {
                        self.thumb_handle = Some(icons.audio.clone());
                        self.ftype = FType::File;
                    // 8. Generic document bucket
                    } else if matches!(theme::bucket_for_ext(ext), Some(theme::GenericBucket::Document)) {
                        self.thumb_handle = Some(icons.doc.clone());
                        self.ftype = FType::File;
                    // 9. Catch-all: pick icon by MIME category
                    } else if mime_type.starts_with("application/") && (
                        mime_type.contains("zip") || mime_type.contains("tar")
                        || mime_type.contains("gzip") || mime_type.contains("compress")
                        || mime_type.contains("7z") || mime_type.contains("rar")
                        || mime_type.contains("bzip") || mime_type.contains("xz")
                    ) {
                        self.thumb_handle = Some(icons.archive.clone());
                        self.ftype = FType::File;
                    } else if mime_type.starts_with("text/") && (
                        mime_type.contains("script") || mime_type.contains("x-")
                        || mime_type == "text/plain"
                        || mime_type.contains("csv")
                        || mime_type.contains("yaml")
                        || mime_type.contains("toml")
                        || mime_type.contains("json")
                        || mime_type.contains("xml")
                        || mime_type.contains("html")
                        || mime_type.contains("javascript")
                        || mime_type.contains("css")
                        || mime_type.contains("markdown")
                    ) {
                        self.thumb_handle = Some(icons.code.clone());
                        self.ftype = FType::File;
                    } else if mime_type.starts_with("video/") {
                        self.thumb_handle = Some(icons.video.clone());
                        self.ftype = FType::File;
                    } else if mime_type.starts_with("image/") {
                        self.thumb_handle = Some(icons.image.clone());
                        self.ftype = FType::File;
                    } else if mime_type.starts_with("audio/") {
                        self.thumb_handle = Some(icons.audio.clone());
                        self.ftype = FType::File;
                    } else if mime_type.starts_with("application/") {
                        // Generic application/octet-stream or other app types
                        // — use the generic document icon as a sensible default
                        self.thumb_handle = Some(icons.doc.clone());
                        self.ftype = FType::File;
                    } else {
                        self.thumb_handle = Some(icons.unknown.clone());
                        self.ftype = FType::File;
                    }
                }
            }
        }
        // The receiver is dropped when the app closes; don't panic.
        let _ = chan.send(self);
    }
}

struct FileIdx<'a> {
    path: String,
    text: Option<&'a str>,
}

enum Inochan {
    NewDirs(Vec<String>),
    Delete(String),
    Create(String),
}
async fn watch_inotify(mut rx: UReceiver<Inochan>, tx: USender<Inochan>) {
    let ino = Inotify::init().expect("Error initializing inotify instance");
    let evbuf = [0; 1024];
    let mut estream = ino.into_event_stream(evbuf).unwrap();
    let mut last_moved: u32 = 0;
    struct Dir {
        name: String,
        created: HashSet<std::ffi::OsString>,
    }
    let mut watches = HashMap::<WatchDescriptor,Dir>::new();
    loop {
        tokio::select! {
            eopt = estream.next() => {
                match eopt {
                    Some(Ok(ev)) => {
                        // A watch is dropped automatically when its directory
                        // disappears; forget it here so that removing the
                        // (already invalid) descriptor later can't fail with EINVAL.
                        if ev.mask.contains(EventMask::IGNORED) {
                            watches.remove(&ev.wd);
                        }
                        let mut moved_file = false;
                        if ev.cookie != last_moved {
                            moved_file = ev.mask.contains(EventMask::MOVED_TO);
                        }
                        if ev.mask.contains(EventMask::MOVED_FROM) {
                            last_moved = ev.cookie;
                        }
                        let create_file = ev.mask == EventMask::CREATE;
                        let create_dir = ev.mask == EventMask::CREATE|EventMask::ISDIR;
                        let write_file = ev.mask.contains(EventMask::CLOSE_WRITE);
                        let deleted = ev.mask.contains(EventMask::DELETE) || ev.mask.contains(EventMask::MOVED_FROM);
                        match(ev.name, watches.get_mut(&ev.wd)) {
                            (Some(name),Some(dir)) => {
                                let path = Path::new(&dir.name).join(name.clone()).to_string_lossy().to_string();
                                    if create_dir {
                                        let _ = tx.send(Inochan::Create(path));
                                    } else if create_file {
                                        dir.created.insert(name);
                                    } else if write_file && dir.created.contains(&name) {
                                        dir.created.remove(&name);
                                        let _ = tx.send(Inochan::Create(path));
                                    } else if deleted {
                                        let _ = tx.send(Inochan::Delete(path));
                                    } else if moved_file {
                                        let _ = tx.send(Inochan::Create(path));
                                    }
                            },
                            _ => {},
                        }
                    },
                    _ => {},
                }
            }
            dirs = rx.recv() => {
                match dirs {
                    Some(Inochan::NewDirs(ls)) => {
                        // Watches for directories that vanished on their own were
                        // already removed by inotify; removing them again fails
                        // with EINVAL, so ignore the errors.
                        for wd in watches.keys() {
                            let _ = estream.watches().remove(wd.clone());
                        }
                        watches.clear();
                        // Adding a watch can fail too (e.g. the directory was
                        // removed in the meantime, or the inotify limit was
                        // reached); skip it rather than killing the watcher.
                        for dir in &ls {
                            if let Ok(wd) = estream.watches().add(dir,
                                                                 WatchMask::CREATE|
                                                                 WatchMask::MOVED_TO|
                                                                 WatchMask::MOVED_FROM|
                                                                 WatchMask::CLOSE_WRITE|
                                                                 WatchMask::DELETE) {
                                watches.insert(wd, Dir{name:dir.to_string(), created:Default::default()});
                            }
                        }
                    },
                    Some(_) => {},
                    // The app is closing; stop watching.
                    None => break,
                }
            }
        }
    }
}

fn shquote(s: &str) -> String {
    if s.contains("\"") {
        return format!("'{}'", s);
    }
    return format!("\"{}\"", s);
}

/// Try to find a working terminal emulator from a list of known terminals.
/// Returns None if no terminal is found.
fn find_terminal() -> Option<String> {
    let terminals = [
        "kitty",
        "alacritty",
        "foot",
        "wezterm",
        "st",
        "konsole",
        "terminator",
        "tilix",
        "xterm",
        "gnome-terminal",
        "xfce4-terminal",
        "urxvt",
    ];
    for term in &terminals {
        if std::process::Command::new("which").arg(term).output().map_or(false, |o| o.status.success()) {
            return Some(term.to_string());
        }
    }
    None
}

impl FilePicker {

    #[inline]
    fn itod(self: &Self, i: usize) -> usize { self.items[i].display_idx }
    #[inline]
    fn dtoi(self: &Self, i: usize) -> usize { self.displayed[i] }

    /// Find an item by the path its widget was built with. Inotify can add or
    /// remove entries between frames, so an index baked into a widget is
    /// stale; the path identifies the row the user actually clicked. An empty
    /// path matches nothing.
    fn item_by_path(self: &Self, path: &str) -> Option<usize> {
        if path.is_empty() { None } else { self.items.iter().position(|item| item.path == path) }
    }

    fn visible_item_by_path(&self, path: &str) -> Option<usize> {
        self.item_by_path(path).filter(|&i| self.items[i].display_idx != usize::MAX)
    }

    fn start_thumbnail(&mut self, i: usize) -> bool {
        let Some(sender) = self.thumb_sender.as_ref() else { return false; };
        let Some(job) = self.items[i].begin_thumbnail(self.view_id) else { return false; };
        tokio::spawn(job.load(sender.clone(), self.icons.clone(), self.conf.thumb_size as u32));
        true
    }

    /// Path of the currently previewed item, empty when nothing is previewed.
    fn preview_path(&self) -> String {
        self.items.get(self.view_image.0).map(|item| item.path.clone()).unwrap_or_default()
    }

    /// Find the next or previous visible item that can be previewed.
    /// `deleted_dix` is the display index of the item that was just removed.
    /// Tries forward first (next item), then backward if that fails.
    fn find_adjacent_preview(self: &Self, deleted_dix: usize) -> Option<(usize, Preview)> {
        let len = self.displayed.len();
        // Try next items first (start at deleted_dix because the item at dix+1
        // shifted into dix after the removal)
        for di in deleted_dix as i64..len as i64 {
            let ii = self.dtoi(di as usize);
            if let pv @ Preview::Image(_) | pv @ Preview::Svg(_) | pv @ Preview::Gif(_) = self.items[ii].preview() {
                return Some((ii, pv));
            }
        }
        // Fall back to previous items
        let start = 0i64.max(deleted_dix as i64 - 1);
        for di in (start..deleted_dix as i64).rev() {
            let ii = self.dtoi(di as usize);
            if let pv @ Preview::Image(_) | pv @ Preview::Svg(_) | pv @ Preview::Gif(_) = self.items[ii].preview() {
                return Some((ii, pv));
            }
        }
        None
    }

    /// Find the adjacent item at a given display index after deletion.
    /// After removal, displayed[deleted_dix] holds what was previously at deleted_dix+1.
    fn find_adjacent_item(self: &Self, deleted_dix: usize) -> Option<usize> {
        let len = self.displayed.len();
        // Try the item that shifted into this position (next in list)
        if deleted_dix < len {
            return Some(self.dtoi(deleted_dix));
        }
        // Fall back to previous item
        if deleted_dix > 0 {
            return Some(self.dtoi(deleted_dix - 1));
        }
        None
    }

    #[inline]
    fn update_scroll(self: &mut Self, y: f32) {
        self.scroll_offset.y = y;
        self.content_viewport.y = y + self.content_y;
    }

    #[inline]
    fn itopos(self: &Self, i: usize) -> Option<Rectangle> {
        // `i` (e.g. last_clicked.iidx) may refer to an item that was removed
        // since it was clicked; return None instead of indexing out of bounds.
        let di = self.items.get(i).map(|item| item.display_idx)?;
        if !self.conf.icon_view {
            let mut rect = Rectangle::default();
            rect.y = di as f32 * ROW_HEIGHT + self.content_y;
            rect.height = ROW_HEIGHT;
            return Some(rect)
        }
        let rs = self.row_sizes.borrow();
        let ri = di / self.pos_state.borrow().max_cols;
        if rs.rows.len() > ri {
            let r = &rs.rows[ri];
            if r.ready {
                let mut rect = Rectangle::default();
                rect.y = r.pos + self.content_y;
                rect.height = r.end_pos - r.pos;
                return Some(rect)
            }
        }
        None
    }

    #[inline]
    fn num_rows(self: &Self, maxcols: usize) -> usize {
        self.displayed.len() / maxcols + if self.displayed.len() % maxcols != 0 { 1 } else { 0 }
    }

    /// Drop selections on items that are no longer in `displayed`.
    ///
    /// `sel` lives on `self.items`, but only items in `self.displayed` are
    /// rendered. Whenever `displayed` is rebuilt (search filtering, clearing
    /// the search, toggling hidden, sorting) an item can leave the view while
    /// still flagged `sel`, which would let `Select`/`Delete`/`RunCmd` act on
    /// files the user can't see. Call this right after assigning `displayed`
    /// so the printed set always matches the visible selection.
    ///
    /// Recomputes `enable_sel_button` and `show_goto` from the surviving
    /// (visible) selections so those reflect reality too.
    fn prune_selection(self: &mut Self) {
        // First drop selections on items that left the view, so `have_sel`
        // reflects only what is actually visible.
        let vis: Vec<usize> = self.displayed.iter().copied().collect();
        for item in self.items.iter_mut() {
            if item.sel && !vis.contains(&item.items_idx) {
                item.sel = false;
            }
        }
        let have_sel = self.displayed.iter().any(|&ii| {
            self.items.get(ii).map(|item| item.sel).unwrap_or(false)
        });
        self.enable_sel_button = self.conf.saving() || self.conf.dir() || have_sel;
        self.show_goto = have_sel && self.dirs.len() > 1;
        // If the previewed item is no longer visible (search filter or hidden
        // toggle), close the preview so we don't keep rendering a file that
        // isn't in the current view.
        if !matches!(self.view_image.1, Preview::None) && !vis.contains(&self.view_image.0) {
            self.view_image = (0, Preview::None);
        }
    }

    fn run_command(self: &mut Self, icmd: usize) -> Command<Message> {
        let cmd = &self.conf.cmds[icmd];
        if cmd.builtin && cmd.label == "Terminal" {
            let cwd = self.dirs[0].clone();
            let cwd_path = PathBuf::from(&cwd);
            if self.conf.terminal.is_empty() {
                // Auto-detect terminal
                match find_terminal() {
                    Some(terminal_cmd) => {
                        tokio::task::spawn_blocking(move || {
                            let parts: Vec<&str> = terminal_cmd.split_whitespace().collect();
                            if parts.is_empty() { return; }
                            let mut cmd = OsCmd::new(parts[0]);
                            if parts.len() > 1 {
                                cmd.args(&parts[1..]);
                            }
                            cmd.arg("-e").arg("bash");
                            match cmd.current_dir(&cwd_path).spawn() {
                                Ok(_) => {},
                                Err(e) => eprintln!("Error opening terminal: {}", e),
                            }
                        });
                    },
                    None => {
                        self.modal = FModal::Error("No terminal emulator found. Set 'Terminal' in config.".into());
                    },
                }
            } else {
                // Use user-configured terminal command (run through bash)
                let filecmd = self.conf.terminal.clone();
                tokio::task::spawn_blocking(move || {
                    match OsCmd::new("bash").arg("-c").arg(filecmd).current_dir(&cwd_path).output() {
                        Ok(output) if !output.status.success() => eprintln!("{}{}",
                                    unsafe{std::str::from_utf8_unchecked(&output.stdout)},
                                    unsafe{std::str::from_utf8_unchecked(&output.stderr)}),
                        Ok(_) => {},
                        Err(e) => eprintln!("Error running command: {}", e)
                    };
                });
            }
            return Command::none();
        }
        if cmd.builtin && cmd.label == "Paste" {
            if self.dirs.len() != 1 {
                self.modal = FModal::Error("Cannot paste when multiple directories are open".into());
                return Command::none();
            }
            self.clipboard_paths.iter_mut().for_each(|path| {
                tokio::spawn(paste(mem::take(path), self.dirs[0].clone(), self.clipboard_cut));
            });
            self.clipboard_paths.clear();
            return Command::none();
        }
        let selected: Vec<&FItem> = self.items.iter().filter(|item| item.sel).collect();
        if !cmd.builtin && self.conf.command_confirmation && !selected.is_empty() && self.pending_cmd.is_none() {
            self.pending_cmd = Some(icmd);
            self.modal = FModal::CommandConfirm(cmd.label.clone());
            return Command::none();
        }
        if cmd.builtin && cmd.label == "Delete" && self.conf.delete_confirmation.need_confirm(false) {
            self.pending_delete_paths = selected.iter().map(|item| item.path.clone()).collect();
            self.modal = FModal::DeleteConfirm(self.pending_delete_paths.clone());
            return Command::none();
        }
        // Handle Rename before the loop so we can return a focus command
        if cmd.builtin && cmd.label == "Rename" {
            if let Some(item) = selected.first() {
                if self.modal == FModal::None {
                    self.new_path.basename = item.path.rsplitn(2, '/').next().unwrap().to_string();
                    self.new_path.full_path = item.path.clone();
                    self.modal = FModal::Rename(item.path.clone());
                    return text_input::focus(self.rename_id.clone());
                } else {
                    self.modal = FModal::Error("Select only one file to rename".into());
                    return Command::none();
                }
            }
        }
        selected.into_iter().for_each(|item| {
            if cmd.builtin {
                match cmd.label.as_str() {
                    "Delete" => if let Err(e) = OsCmd::new("rm").arg("-rf").arg(&item.path).output() {
                        eprintln!("Error deleting {}: {}", item.path, e);
                    },
                    "Cut" => {
                        self.clipboard_paths.push(item.path.clone());
                        self.clipboard_cut = true;
                    },
                    "Copy" => {
                        self.clipboard_paths.push(item.path.clone());
                        self.clipboard_cut = false;
                    },
                    &_ => {},
                }
            } else {
                let path = Path::new(item.path.as_str());
                let fname = path.file_name().unwrap().to_string_lossy();
                let part = match fname.splitn(2, '.').next() {
                    Some(s) => s,
                    None => &fname,
                };
                let quoted_fname = shquote(fname.as_ref());
                let quoted_part = shquote(part.as_ref());
                let dir = path.parent().unwrap();
                let filecmd = cmd.cmd.replace("[path]", shquote(&item.path).as_str())
                    .replace("[dir]", &shquote(&dir.to_string_lossy()).as_str())
                    .replace("[Dir]", dir.to_string_lossy().as_ref())
                    .replace("[ext]", format!(".{}", &match path.extension() {
                        Some(s)=>s.to_string_lossy(),
                        None=> std::borrow::Cow::Borrowed(""),
                    }).as_str())
                    .replace("[name]", &quoted_fname)
                    .replace("[Name]", &fname)
                    .replace("[part]", &quoted_part)
                    .replace("[Part]", part);
                let cwd = dir.to_owned();
                eprintln!("CMD:{}", filecmd);
                tokio::task::spawn_blocking(move || {
                    match OsCmd::new("bash").arg("-c").arg(filecmd).current_dir(cwd).output() {
                        Ok(output) if !output.status.success() => eprintln!("{}{}",
                                                unsafe{std::str::from_utf8_unchecked(&output.stdout)},
                                                unsafe{std::str::from_utf8_unchecked(&output.stderr)}),
                        Ok(_) => {},
                        Err(e) => eprintln!("Error running command: {}", e)
                    };
                });
            }
        });
        Command::none()
    }

    fn keep_in_view(self: &mut Self, w: Rectangle, v: Rectangle) -> Command<Message> {
        let wbot = w.y + w.height;
        let abspos = if w.y < v.y {
            w.y
        } else if wbot > v.y + v.height {
           wbot - v.height
        } else { -1.0 };
        if abspos >= 0.0 {
            let offset = scrollable::AbsoluteOffset{x:0.0, y:abspos - self.content_y};
            self.update_scroll(offset.y);
            return scrollable::scroll_to(self.scroll_id.clone(), offset);
        }
        Command::none()
    }

    fn click_item(self: &mut Self, ii: usize, shift: bool, ctrl: bool, always_sel: bool) {
        // An item outside the view (filtered out by a search or a hidden
        // toggle) has no display position and cannot be range-selected.
        if ii >= self.items.len() || self.items[ii].display_idx == usize::MAX {
            self.last_clicked = LastClicked::default();
            return;
        }
        let isdir = self.items[ii].isdir();
        self.last_clicked = LastClicked{
            new: true,
            nav_id: self.nav_id,
            iidx: ii,
            didx: self.items[ii].display_idx,
            size: if isdir { None } else {
                let bytes = self.items[ii].size as f64;
                Some(if bytes > 1073741824.0 { format!("{:.2}GB", bytes/1073741824.0 ) }
                else if bytes > 1048576.0 { format!("{:.1}MB", bytes/1048576.0 ) }
                else if bytes > 1024.0 { format!("{:.0}KB", bytes/1024.0 ) }
                else { format!("{:.0}B", bytes) })
                }
        };
        let prevsel = self.items.iter().filter_map(|item| {
            if item.sel {
                Some(item.items_idx)
            } else {
                None
            }
        }).collect::<Vec<usize>>();
        if self.conf.dir() && !isdir {
            prevsel.into_iter().for_each(|j|self.items[j].sel = false);
            return;
        }
        while (self.conf.multi() || isdir) && shift && prevsel.len() > 0 {
            let prevdir = self.items[prevsel[0]].isdir();
            if prevdir != isdir {
                break;
            }
            let mut lo = self.items[ii].display_idx;
            let mut hi = lo;
            prevsel.iter().for_each(|j| {
                lo = lo.min(self.items[*j].display_idx);
                hi = hi.max(self.items[*j].display_idx);
            });
            // An off-view selection can carry a display index past the end of
            // `displayed`; clamp to what is actually visible.
            hi = hi.min(self.displayed.len().saturating_sub(1));
            self.show_goto = false;
            for j in lo..=hi {
                let sel = self.items[self.displayed[j]].isdir() == isdir;
                let item = &mut self.items[self.displayed[j]];
                if sel && item.recursed {
                    self.show_goto = true;
                }
                item.sel = sel;
            }
            return;
        }
        self.show_goto = false;
        if always_sel || !self.items[ii].sel {
            self.items[ii].sel = true;
            self.show_goto = self.items[ii].recursed || self.dirs.len() > 1;
        } else if prevsel.len() == 1 || ctrl {
            self.items[ii].sel = false;
        }
        let mut any_selected = false;
        prevsel.into_iter().filter(|j|*j != ii).for_each(|j| {
            if !(ctrl && (self.conf.multi()||isdir)) || self.items[j].isdir() != isdir {
                self.items[j].sel = false;
            } else {
                self.show_goto |= self.items[j].recursed || self.dirs.len() > 1;
                any_selected = true;
            }
        });
        self.pathbar = if self.items[ii].sel {
            any_selected = true;
            self.items[ii].path.clone()
        } else {
            self.last_clicked.size = None;
            self.dirs[0].clone()
        };
        self.enable_sel_button = any_selected || self.conf.saving() || self.conf.dir();
    }

    fn load_dir(self: &mut Self) {
        let mut ret = vec![];
        let mut displayed = vec![];
        let mut inodirs = vec![];
        self.nav_id = self.nav_id.wrapping_add(1);
        for dir in self.dirs.iter() {
            match std::fs::read_dir(dir.as_str()) {
                Ok(rd) => {
                    inodirs.push(dir.clone());
                    rd.map(|f| f.unwrap().path()).for_each(|path| {
                        ret.push(FItem::new(path.into(), self.nav_id));
                        if self.conf.show_hidden || !ret.last().unwrap().hidden {
                            displayed.push(ret.len()-1);
                        }
                    });
                },
                Err(e) => eprintln!("Error reading dir {}: {}", dir, e),
            }
        }
        self.searchbar.clear();
        // The inotify watcher may already be gone; don't crash if the send fails.
        if let Some(sender) = self.ino_updater.clone() {
            if sender.send(Inochan::NewDirs(inodirs)).is_err() {
                self.ino_updater = None;
            }
        }
        self.items = ret;
        self.items.iter_mut().enumerate().for_each(|(i,item)|item.items_idx = i);
        self.displayed = displayed;
        self.enable_sel_button = self.conf.saving() || self.conf.dir();
        self.prune_selection();
        self.update_searcher_items();
    }

    fn directory_view(&self) -> Vec<usize> {
        self.items.iter().enumerate().filter_map(|(i, item)| {
            (!item.recursed && (self.conf.show_hidden || !item.hidden)).then_some(i)
        }).collect()
    }

    fn search_candidates(&self) -> Vec<usize> {
        self.items.iter().enumerate().filter_map(|(i, item)| {
            ((self.conf.recursive_search || !item.recursed) && (self.conf.show_hidden || !item.hidden)).then_some(i)
        }).collect()
    }

    fn update_searcher_items(&mut self) {
        let paths = self.items.iter().map(|item| item.path.clone()).collect();
        self.send_search_events([
            SearchEvent::NewItems(paths, self.nav_id),
            SearchEvent::NewView(self.search_candidates()),
        ]);
    }

    fn add_searcher_items(&mut self, paths: Vec<String>, candidates: Vec<usize>) {
        self.send_search_events([SearchEvent::AddItems(paths), SearchEvent::AddView(candidates)]);
    }

    fn update_searcher_visible(&mut self, candidates: Vec<usize>) {
        self.send_search_events([SearchEvent::NewView(candidates)]);
        self.request_search();
    }

    fn send_search_events(&mut self, events: impl IntoIterator<Item = SearchEvent>) {
        if let Some(sender) = self.search_commander.as_ref() {
            if events.into_iter().any(|event| sender.send(event).is_err()) {
                self.search_commander = None;
            }
        }
    }

    fn request_search(&mut self) {
        if !self.searchbar.is_empty() {
            self.search_request = self.search_request.wrapping_add(1);
            self.send_search_events([SearchEvent::Search(self.searchbar.clone(), self.search_request, self.conf.fuzzy_search)]);
            self.search_running = self.search_commander.is_some();
        }
    }

    fn refresh_search(&mut self) {
        if !self.search_running {
            self.request_search();
        }
    }

    fn rem_bookmark(self: &mut Self, idx: usize) {
        self.conf.bookmarks.remove(idx);
        self.conf.update(true);
    }

    fn add_bookmark(self: &mut Self, dragged: usize, target: Option<i32>) {
        let item = &self.items[dragged];
        let label = item.path.rsplitn(2,'/').next().unwrap();
        match target {
            Some(i) if i >= 0 => {
                // TODO: multi-dir bookmark?
                self.conf.bookmarks.push(Bookmark::new(label, item.path.as_str()));
                self.conf.update(true);
            },
            Some(_) => {
                self.conf.bookmarks.push(Bookmark::new(label, item.path.as_str()));
                self.conf.update(true);
            },
            None => {},
        }
    }

    fn exit(self: &mut Self) {
        if self.conf.keep_open {
            return;
        }
        self.conf.update(false);
        process::exit(0);
    }

    /// Build the settings menu items.
    fn build_settings_menu(&self) -> Vec<Item<'static, Message, iced::Theme, iced::Renderer>> {
        use iced_aw::menu::Item;
        vec![
            Item::new(menu_button(if self.conf.icon_view { "List View" } else { "Icon View" }, Message::ChangeView)),
            Item::new(menu_button("Sort A-Z", Message::Sort(1))),
            Item::new(menu_button("Sort Z-A", Message::Sort(2))),
            Item::new(menu_button("Sort Newest first", Message::Sort(3))),
            Item::new(menu_button("Sort Oldest first", Message::Sort(4))),
            Item::new(menu_button_checkbox("Show Hidden", self.conf.show_hidden, Message::ShowHidden(!self.conf.show_hidden))),
            Item::new(menu_button_checkbox("Recursive Search", self.conf.recursive_search, Message::SetRecursive(!self.conf.recursive_search))),
            Item::new(menu_button_checkbox("Fuzzy Search", self.conf.fuzzy_search, Message::SetFuzzySearch(!self.conf.fuzzy_search))),
            Item::new(Element::<Message, iced::Theme, iced::Renderer>::from(text(format!("Thumbnail size:{}", self.conf.thumb_size)))),
            Item::new(Element::<Message, iced::Theme, iced::Renderer>::from(slider(50.0..=500.0, self.conf.thumb_size, Message::Thumbsize))),
            Item::new(menu_button("Themes & Fonts", Message::ToggleThemePane)),
        ]
    }

    /// Build the theme and font selection pane.
    fn build_theme_pane(&self) -> Element<'static, Message> {
        let font = self.font;
        let mut col = Column::new().padding(10.0).spacing(10.0);

        // Close button at top
        col = col.push(Button::new(Text::new("Close"))
            .on_press(Message::ToggleThemePane)
            .style(style::red_close_theme())
            .width(Length::Fill)
            .padding(2.0));

        // Icon themes section
        let mut theme_col = Column::new().spacing(5.0);
        let mut theme_title = Text::new("Icon Themes").size(16);
        if let Some(f) = font { theme_title = theme_title.font(f); }
        theme_col = theme_col.push(container(theme_title)
            .padding(Padding { left: 5.0, ..Padding::ZERO }));
        theme_col = theme_col.push(Rule::horizontal(2.0));
        let is_none = self.conf.icon_theme.as_deref() == Some("None") || self.conf.icon_theme.is_none();
        theme_col = theme_col.push(theme_button(is_none, "None"));
        let is_default = self.conf.icon_theme.as_deref() == Some("System default");
        theme_col = theme_col.push(theme_button(is_default, "System default"));
        
        if self.discovering_themes_and_fonts {
            let mut loading = Text::new("Loading...").size(13);
            if let Some(f) = font { loading = loading.font(f); }
            theme_col = theme_col.push(container(loading)
                .padding(Padding { left: 5.0, ..Padding::ZERO }));
        } else if let Some(themes) = &self.icon_themes {
            for theme_name in themes {
                let is_selected = self.conf.icon_theme.as_deref() == Some(theme_name.as_str());
                theme_col = theme_col.push(theme_button(is_selected, theme_name));
            }
        }
        col = col.push(theme_col);

        // Fonts section
        let mut font_col = Column::new().spacing(5.0);
        let mut font_title = Text::new("Fonts").size(16);
        if let Some(f) = font { font_title = font_title.font(f); }
        font_col = font_col.push(container(font_title)
            .padding(Padding { left: 5.0, ..Padding::ZERO }));
        font_col = font_col.push(Rule::horizontal(2.0));
        
        let font_is_default = self.conf.font_name.is_none();
        font_col = font_col.push(font_button("System default", font_is_default, "System default"));
        
        if self.discovering_themes_and_fonts {
            let mut loading = Text::new("Loading...").size(13);
            if let Some(f) = font { loading = loading.font(f); }
            font_col = font_col.push(container(loading)
                .padding(Padding { left: 5.0, ..Padding::ZERO }));
        } else if let Some(fonts) = &self.font_names {
            for (name, _) in fonts {
                let is_selected = self.conf.font_name.as_deref() == Some(name.as_str());
                font_col = font_col.push(font_button(name, is_selected, name));
            }
        }
        col = col.push(font_col);

        // Close button at bottom
        col = col.push(Button::new(Text::new("Close"))
            .on_press(Message::ToggleThemePane)
            .style(style::red_close_theme())
            .width(Length::Fill)
            .padding(2.0));

        Scrollable::new(col).into()
    }

    /// Build the preview pane showing thumbnails of selected files (list mode only).
    fn build_preview_pane(&self) -> Element<'static, Message> {
        let font = self.font;
        let mut col = Column::new().padding(10.0).spacing(10.0);
        let selected: Vec<_> = self.items.iter().filter(|item| item.sel).collect();
        if selected.is_empty() {
            let mut hint = Text::new("No files selected").size(13);
            if let Some(f) = font { hint = hint.font(f); }
            col = col.push(container(hint).padding(5.0));
        } else {
            for item in selected {
                let mut item_col = Column::new().spacing(2.0);
                // Thumbnail (full width of the pane)
                if let Some(h) = &item.thumb_handle {
                    item_col = item_col.push(
                        image(h.clone()).width(Length::Fill)
                    );
                }
                // Filename (owned String to avoid lifetime issues)
                let filename: String = item.path.rsplitn(2, '/').next().unwrap().to_string();
                let mut name_txt = Text::new(filename).size(12);
                if let Some(f) = font { name_txt = name_txt.font(f); }
                item_col = item_col.push(container(name_txt)
                    .padding(Padding { left: 5.0, ..Padding::ZERO }));
                col = col.push(item_col);
            }
        }
        Scrollable::new(col).into()
    }
}

async fn paste(path: String, dest: String, cut: bool) {
    let _ = tokio::process::Command::new(if cut { "mv" } else { "cp" })
        .arg(path).arg(dest).output().await;
}

impl Icons {
    fn new(thumbsize: f32, icon_theme: Option<String>, no_cache: bool) -> Self {
        let home = std::env::var("HOME").unwrap();
        let tpath = Path::new(&home).join(".cache").join("pikeru").join("thumbnails");
        let cando_pdf = std::process::Command::new("which").arg("pdftoppm").output().map_or(false, |output| output.status.success());
        let cando_epub = std::process::Command::new("which").arg("epub-thumbnailer").output().map_or(false, |output| output.status.success());
        let theme_name = icon_theme.as_deref();

        // Try system icon themes first; fall back to bundled assets.
        let folder = Self::load_system_icon(
            theme::get_folder_icon_path(theme_name),
            include_bytes!("../assets/folder7.svg"),
            thumbsize,
        );
        let unknown = Self::load_system_icon(
            theme::get_unknown_icon_path(theme_name),
            include_bytes!("../assets/file6.svg"),
            thumbsize,
        );
        let doc = Self::load_system_icon(
            theme::get_document_icon_path(theme_name),
            include_bytes!("../assets/document.svg"),
            thumbsize,
        );
        let error = Self::load_system_icon(
            theme::get_error_icon_path(theme_name),
            include_bytes!("../assets/error.svg"),
            thumbsize,
        );
        let audio = Self::load_system_icon(
            theme::get_audio_icon_path(theme_name),
            include_bytes!("../assets/music4.svg"),
            thumbsize,
        );

        // Per-MIME-type icons — these are the new expanded file type support.
        // Each one tries themed icon first, then bundled fallback.
        let archive = Self::load_system_icon(
            theme::get_icon_path("package-x-generic", theme_name)
                .or_else(|| theme::get_icon_path("application-x-compressed", theme_name)),
            include_bytes!("../assets/archive.svg"),
            thumbsize,
        );
        let code = Self::load_system_icon(
            theme::get_icon_path("text-x-script", theme_name)
                .or_else(|| theme::get_icon_path("text-x-generic", theme_name)),
            include_bytes!("../assets/code-svgrepo-com.svg"),
            thumbsize,
        );
        let pdf_icon = Self::load_system_icon(
            theme::get_icon_path("application-pdf", theme_name)
                .or_else(|| theme::get_icon_path("x-office-document", theme_name)),
            include_bytes!("../assets/document.svg"),
            thumbsize,
        );
        let epub_icon = Self::load_system_icon(
            theme::get_icon_path("application-epub+zip", theme_name)
                .or_else(|| theme::get_icon_path("x-office-document", theme_name)),
            include_bytes!("../assets/document.svg"),
            thumbsize,
        );
        let video = Self::load_system_icon(
            theme::get_icon_path("video-x-generic", theme_name)
                .or_else(|| theme::get_icon_path("x-content-video", theme_name)),
            include_bytes!("../assets/video-file.svg"),
            thumbsize,
        );
        let image = Self::load_system_icon(
            theme::get_icon_path("image-x-generic", theme_name)
                .or_else(|| theme::get_icon_path("x-office-document", theme_name)),
            include_bytes!("../assets/image-file.svg"),
            thumbsize,
        );

        Self {
            folder,
            unknown,
            doc,
            error,
            audio,
            archive,
            code,
            pdf_icon,
            epub_icon,
            video,
            image,
            thumb_dir: tpath.to_string_lossy().to_string(),
            settings: svg::Handle::from_memory(include_bytes!("../assets/settings2.svg")),
            updir: svg::Handle::from_memory(include_bytes!("../assets/up2.svg")),
            newdir: svg::Handle::from_memory(include_bytes!("../assets/newdir2.svg")),
            cmds: svg::Handle::from_memory(include_bytes!("../assets/cmd2.svg")),
            goto: svg::Handle::from_memory(include_bytes!("../assets/goto2.svg")),
            cando_pdf,
            cando_epub,
            theme_name: icon_theme,
            no_cache,
        }
    }

    /// Load an icon from the system icon theme, falling back to a bundled asset.
    ///
    /// If the system icon is SVG, it is prerendered to pixels.
    /// If it is PNG (or XPM), it is decoded with the `image` crate.
    /// If no system icon is found, the bundled fallback bytes are prerendered as SVG.
    fn load_system_icon(
        system_icon: Option<(PathBuf, linicon::IconType)>,
        fallback_bytes: &[u8],
        thumbsize: f32,
    ) -> Handle {
        match system_icon {
            Some((path, icon_type)) => {
                match &icon_type {
                    linicon::IconType::SVG => {
                        let bytes = match std::fs::read(&path) {
                            Ok(b) => b,
                            Err(_) => return Self::prerender_svg(fallback_bytes, thumbsize),
                        };
                        Self::prerender_svg(&bytes, thumbsize)
                    }
                    linicon::IconType::PNG | linicon::IconType::XMP => {
                        // Decode the raster image and convert to a Handle.
                        match std::fs::read(&path) {
                            Ok(bytes) => {
                                match img::load_from_memory(&bytes) {
                                    Ok(img) => {
                                        let rgba = img.into_rgba8();
                                        let (w, h) = (rgba.width(), rgba.height());
                                        Handle::from_pixels(w, h, rgba.into_raw())
                                    }
                                    Err(_) => Self::prerender_svg(fallback_bytes, thumbsize)
                                }
                            }
                            Err(_) => Self::prerender_svg(fallback_bytes, thumbsize)
                        }
                    }
                }
            }
            None => Self::prerender_svg(fallback_bytes, thumbsize)
        }
    }
    fn prerender_svg(img_bytes: &[u8], thumbsize: f32) -> Handle {
        let opts = resvg::usvg::Options::default();
        let tree = resvg::usvg::Tree::from_data(img_bytes.as_ref(), &opts).unwrap();
        let (w, h) = (tree.size().width(), tree.size().height());
        let scale = thumbsize as f32 * 0.8 / w.max(h);
        let w = (w * scale) as u32;
        let h = (h * scale) as u32;
        let numpix = w * h * 4;
        let transforem = tiny_skia::Transform::from_scale(scale, scale);
        let mut pixels = vec![0; numpix as usize];
        let mut pixmap = tiny_skia::PixmapMut::from_bytes(&mut pixels, w, h).unwrap();
        resvg::render(&tree, transforem, &mut pixmap);
        Handle::from_pixels(w, h, pixels)
    }

    /// Look up the best icon for a given MIME type and extension from the
    /// selected theme. Returns `Some(handle)` if found, `None` to fall back
    /// to generic buckets.
    fn lookup_themed_icon(&self, mime: &str, ext: &str, thumbsize: u32) -> Option<Handle> {
        let theme_name = self.theme_name.as_deref();
        // Try MIME-based candidates (each with its own fallback chain)
        if let Some(candidates) = theme::mime_icon_candidates(mime) {
            for icon_name in &candidates {
                if let Some((path, icon_type)) = theme::get_icon_path(icon_name, theme_name) {
                    return Some(Self::load_system_icon(Some((path, icon_type)), include_bytes!("../assets/file6.svg"), thumbsize as f32));
                }
            }
        }

        // Secondary: extension-specific lookup
        let ext_icons: &[&str] = match ext {
            // Code — try language-specific first, fall back to generic script
            "rs" => &["text-x-rustsrc", "text-rust", "text-x-script"],
            "go" => &["text-x-go", "text-x-script"],
            "rb" => &["text-x-ruby", "text-x-script"],
            "java" => &["text-x-java", "text-x-script"],
            "php" => &["text-x-php", "text-x-script"],
            "c" | "h" | "cpp" | "hpp" | "cc" | "hh" | "cxx" | "hxx" => {
                &["text-x-c", "text-x-c++", "text-x-h"]
            }
            "cs" => &["text-x-csharp", "text-x-script"],
            "swift" => &["text-x-swift", "text-x-script"],
            "kt" | "kts" => &["text-x-kotlin", "text-x-script"],
            "lua" => &["text-x-lua", "text-x-script"],
            "zig" => &["text-x-zig", "text-x-script"],
            "nim" => &["text-x-nim", "text-x-script"],
            // Config / data formats
            "json" => &["application-json", "text-x-script"],
            "toml" => &["application-toml", "text-toml", "application-json"],
            "yaml" | "yml" => &["text-yaml", "text-x-script"],
            "ini" | "conf" | "cfg" => &["application-x-desktop", "x-office-document"],
            "csv" => &["text-csv", "application-vnd.oasis.opendocument.spreadsheet", "x-office-spreadsheet"],
            // Marked-up text
            "md" | "mkd" | "markdown" => &["text-x-markdown", "text-x-generic"],
            // Archives — try specific first, generic last
            "gz" => &["application-gzip", "package-x-generic"],
            "bz2" => &["application-x-bzip2", "package-x-generic"],
            "xz" | "lzma" => &["application/x-xz", "package-x-generic"],
            "tgz" | "tar.gz" => &["application-x-tar", "package-x-generic"],
            "7z" => &["application-x-7zip", "package-x-generic"],
            "rar" => &["application-x-rar", "package-x-generic"],
            // Video (non-thumbnailed)
            "3gp" => &["video-3gpp", "video-x-generic"],
            // Audio (non-thumbnailed)
            "mid" | "midi" => &["audio-midi", "audio-x-generic"],
            // Image (non-thumbnailed)
            "exr" => &["image-exr", "image-x-generic"],
            "psd" => &["image-psd", "image-x-generic"],
            "ai" => &["application-postscript", "image-x-generic"],
            // Misc
            "torrent" => &["application-x-bittorrent", "package-x-generic"],
            "vmdk" | "vdi" | "qcow2" => &["drive-harddisk", "package-x-generic"],
            "desktop" => &["application-x-desktop", "x-office-document"],
            "iso" => &["x-iso9660-image", "drive-harddisk", "media-optical"],
            "py" => &["text-x-python", "text-x-script"],
            // Fallback for unknown extensions — try a generic script icon
            _ => &[],
        };

        // Tertiary: extension-specific candidates
        for icon_name in ext_icons {
            if let Some((path, icon_type)) = theme::get_icon_path(icon_name, theme_name) {
                return Some(Self::load_system_icon(Some((path, icon_type)), include_bytes!("../assets/file6.svg"), thumbsize as f32));
            }
        }

        None
    }
}

impl Bookmark {
    fn new(label: &str, path: &str) -> Self {
        Bookmark {
            label: label.into(),
            path: path.into(),
            id: CId::new(label.to_string()),
        }
    }
}

impl Cmd {
    fn new(label: &str, cmd: &str) -> Self {
        Cmd {
            label: label.into(),
            cmd: cmd.into(),
            builtin: false,
        }
    }

    fn builtin(label: &str) -> Self {
        Cmd {
            label: label.into(),
            cmd: Default::default(),
            builtin: true,
        }
    }
}

enum ClickType {
    Single,
    Double,
    Pass,
}
#[derive(Default)]
struct ClickTimer {
    clicked: Option<(String, Instant)>,
    preclicked: Option<(String, Instant)>,
}
impl ClickTimer {
    fn forget(&mut self, path: &str) {
        if self.preclicked.as_ref().is_some_and(|(p, _)| p == path) {
            self.preclicked = None;
        }
        if self.clicked.as_ref().is_some_and(|(p, _)| p == path) {
            self.clicked = None;
        }
    }

    fn preclick(&mut self, path: String) {
        self.preclicked = Some((path, Instant::now()));
    }

    fn click(&mut self, path: String, always_valid: bool) -> ClickType {
        let press = self.preclicked.take();
        if !always_valid && !press.is_some_and(|(p, t)| p == path && t.elapsed().as_secs() <= 1) {
            return ClickType::Pass;
        }
        let time = Instant::now();
        let double = self.clicked.as_ref().is_some_and(|(p, t)| {
            p == &path && time - *t <= Duration::from_millis(300)
        });
        self.clicked = Some((path, time));
        if double { ClickType::Double } else { ClickType::Single }
    }
}


fn vid_frame(src: &str, thumbnail: Option<u32>, savepath: Option<&PathBuf>) -> Option<Handle> {
    let mut decoder = if let Some(thumbsize) = thumbnail {
        DecoderBuilder::new(Location::File(src.into()))
            .with_resize(Resize::Fit(thumbsize, thumbsize)).build().ok()?
    } else {
        Decoder::new(Location::File(src.into())).ok()?
    };
    let (w, h) = decoder.size_out();
    // Scan up to 30 frames for a non-black one
    let mut chosen_frame = None;
    let mut brightest = -1.0;
    for decoded in decoder.decode_iter().take(30) {
        if let Ok(frame) = decoded {
            let rgb = frame.1.slice(ndarray::s![.., .., ..]).to_slice()?;
            // Calculate average brightness
            let avg_brightness_x_3 = rgb.chunks_exact(3)
                .map(|pix| unsafe{*pix.get_unchecked(0)} as u32 +
                        unsafe{*pix.get_unchecked(1)} as u32 +
                        unsafe{*pix.get_unchecked(2)} as u32)
                .sum::<u32>() as f32 / (rgb.len() as f32 / 3.0);
            if avg_brightness_x_3 > 60.0 {
                chosen_frame = Some(frame);
                break;
            } else if avg_brightness_x_3 > brightest {
                brightest = avg_brightness_x_3;
                chosen_frame = Some(frame);
            }
        }
    }
    let frame = chosen_frame?;
    let rgb = frame.1.slice(ndarray::s![.., .., ..]).to_slice()?;
    let mut rgba = vec![255; rgb.len() * 4 / 3];
    for i in 0..rgb.len() / 3 {
        unsafe {
            let i3 = i * 3;
            let i4 = i * 4;
            *rgba.get_unchecked_mut(i4) = *rgb.get_unchecked(i3);
            *rgba.get_unchecked_mut(i4 + 1) = *rgb.get_unchecked(i3 + 1);
            *rgba.get_unchecked_mut(i4 + 2) = *rgb.get_unchecked(i3 + 2);
        }
    }
    if let Some(out) = savepath {
        let encoder = webp::Encoder::from_rgba(rgba.as_ref(), w, h);
        let wp = encoder.encode_simple(false, 50.0).unwrap();
        std::fs::write(out, &*wp).unwrap();
    }
    Some(Handle::from_pixels(w, h, rgba))
}

async fn search_loop(mut commands: UReceiver<SearchEvent>,
                     result_sender: USender<SearchEvent>) {
    let mut items = vec![];
    let mut displayed = vec![];
    let mut nav_id = 0;
    let semantics = RefCell::new(HashMap::<String,&'static str>::new());
    let matcher = fuzzy_matcher::skim::SkimMatcherV2::default();
    loop {
        match commands.recv().await {
            Some(SearchEvent::NewItems(paths, nid)) => {
                nav_id = nid;
                items = paths.into_iter().map(|path| {
                    let sem = semantics.borrow();
                    let text = sem.get(&path).copied();
                    FileIdx {
                        path,
                        text,
                    }
                }).collect();
            },
            Some(SearchEvent::AddItems(paths)) => {
                let sem = semantics.borrow();
                let mut new_items = paths.into_iter().map(|path| {
                    let text = sem.get(&path).copied();
                    FileIdx {
                        path,
                        text,
                    }
                }).collect::<Vec<FileIdx<'_>>>();
                items.append(&mut new_items);
            },
            Some(SearchEvent::NewView(didxs)) => {
                displayed = didxs;
            }
            Some(SearchEvent::AddView(mut didxs)) => {
                displayed.append(&mut didxs);
            }
            Some(SearchEvent::AddSemantics(new_sem)) => {
                let mut sem = semantics.borrow_mut();
                new_sem.into_iter().for_each(|ps|{sem.insert(ps.0, Box::leak(ps.1.into_boxed_str()));});
                items.iter_mut().for_each(|item|{
                    if item.text == None {
                        item.text = sem.get(&item.path).copied();
                    }
                });
            },
            Some(SearchEvent::Search(term, request, fuzzy)) => {
                let lowercase_term = term.to_lowercase();
                let case_sensitive = term.chars().any(|c| c.is_ascii_uppercase());
                let substring_match = |text: &str| {
                    if case_sensitive {
                        text.contains(term.as_str())
                    } else {
                        text.to_lowercase().contains(lowercase_term.as_str())
                    }
                };
                let mut results = displayed.iter().filter_map(|i| {
                    let item = &items[*i];
                    let path = Path::new(item.path.as_str());
                    let name = match path.file_name() {
                        Some(p) => p.to_string_lossy(),
                        None => path.to_string_lossy(),
                    };
                    let (name_match, sem_match) = if fuzzy {
                        (
                            matcher.fuzzy_match(name.as_ref(), term.as_str()),
                            match item.text {
                                Some(text) => matcher.fuzzy_match(text, term.as_str()),
                                None => None,
                            },
                        )
                    } else {
                        (
                            substring_match(name.as_ref()).then_some(1),
                            match item.text {
                                Some(text) => substring_match(text).then_some(1),
                                None => None,
                            },
                        )
                    };
                    match (name_match, sem_match) {
                        (Some(a), Some(b)) => Some((*i, a.max(b))),
                        (Some(a), None) => Some((*i, a)),
                        (None, Some(b)) => Some((*i, b)),
                        (None, None) => None,
                    }
                }).collect::<Vec<_>>();
                results.sort_by(|a,b|b.1.cmp(&a.1));
                let _ = result_sender.send(SearchEvent::Results(results, nav_id, items.len(), term, request));
            },
            Some(_) => {},
            // The command channel is closed when the app is closing.
            None => break,
        }
    }
}

enum RecMsg {
    NewNav(Vec::<String>, u8),
    FetchMore(u8, bool),
    NextItems(Vec<FItem>, u8),
    SetRecursive(bool),
    Done(u8),
}

async fn recursive_add(mut updates: UReceiver<RecMsg>,
                       results: USender<RecMsg>,
                       selfy: USender<RecMsg>,
                       semchan: USender<SearchEvent>,
                       gitignore_txt: String,
                       respect_gitignore: bool,
                       do_index: bool,
                       initial_recursive: bool) {
    let mut nav_id = 0;
    let mut recursive = initial_recursive;
    let mut dirs = vec![];
    let mut ignores: Vec<Vec<Arc<gitignore::Gitignore>>> = vec![];
    let mut indexer = IndexProxy::new(do_index).await;
    indexer.configure(respect_gitignore, gitignore_txt.as_str()).await;
    let mut ig_builder = gitignore::GitignoreBuilder::new("");
    gitignore_txt.lines().for_each(|line|{ig_builder.add_line(None, line).unwrap();});
    let top_ignore = Arc::new(ig_builder.build().unwrap());
    loop {
        match updates.recv().await {
            Some(RecMsg::SetRecursive(rec)) => {
                recursive = rec;
            },
            Some(RecMsg::NewNav(new_dirs, nid)) => {
                dirs = new_dirs;
                ignores = dirs.iter().map(|_|vec![top_ignore.clone()]).collect();
                nav_id = nid;
                let _ = selfy.send(RecMsg::FetchMore(nid, false));
            }
            Some(RecMsg::FetchMore(nid, get_items)) => {
                if nid != nav_id {
                    continue;
                }
                let mut new_items = vec![];
                let mut next_dirs = vec![];
                let mut next_ignores = vec![];
                let semantics = indexer.update(&dirs).await;
                if !semantics.is_empty() {
                    let _ = semchan.send(SearchEvent::AddSemantics(semantics));
                }
                if !recursive {
                    let _ = results.send(RecMsg::Done(nid));
                    continue;
                }
                for (i, dir) in dirs.iter().enumerate() {
                    match std::fs::read_dir(dir.as_str()) {
                        Ok(rd) => {
                            if respect_gitignore {
                                let local_ignore = Path::new(&dir).join(".gitignore");
                                if local_ignore.is_file() {
                                    ignores[i].push(Arc::new(gitignore::Gitignore::new(local_ignore).0));
                                }
                            }
                            rd.filter_map(|r| match r { Ok(d) => Some(d.path()), Err(_) => None, }).for_each(|path| {
                                let ignored = ignores[i].iter().any(|g|match g.matched(&path, path.is_dir()) {
                                    Match::Ignore(_) => true,
                                    _ => false,
                                });
                                if ignored {
                                    return;
                                }
                                if path.is_dir() {
                                    next_dirs.push(path.to_string_lossy().to_string());
                                    next_ignores.push(ignores[i].clone());
                                }
                                if get_items {
                                    let mut item = FItem::new(path.into(), nid);
                                    item.recursed = true;
                                    new_items.push(item);
                                }
                            });
                        },
                        Err(e) => eprintln!("Error reading dir {}: {}", dir, e),
                    }
                }
                dirs = next_dirs;
                ignores = next_ignores;
                if !new_items.is_empty() {
                    let _ = results.send(RecMsg::NextItems(new_items, nid));
                }
                if dirs.is_empty() {
                    let _ = results.send(RecMsg::Done(nid));
                }
            },
            _ => {},
        };
    }
}
