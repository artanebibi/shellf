//! The session form (spec F2; decision 061 for what M2 shows): New (Ctrl+Shift+N), Edit,
//! "New session here" on a folder and "Save as session…" after a quick connect.
//!
//! Basic fields are always visible; "Advanced" opens Auth details, Connection, On login,
//! Look and Keys. A saved password, passphrase or key is never loaded into the form: it stays
//! in the vault unless the user types a new one or removes it (decision 063). The form wipes
//! its fields when it closes or the app locks.

use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    ClickEvent, Context, Entity, EventEmitter, FontWeight, PathPromptOptions, SharedString,
    Subscription, Window, div, prelude::*, relative,
};

use super::theme::px;
use shellf_core::{
    Auth, ConnectionOptions, CursorStyle, FolderId, KeyId, KeyKind, KeyOptions, KeyRef, Look,
    OnLogin, RgbColor, SecretString, Session, SessionId, StoredKey, VaultData,
};
use zeroize::Zeroizing;

use super::place_picker::{PlaceChanged, PlaceKind, PlacePicker};
use super::text_field::{TextField, TextFieldEvent};
use super::theme;
use super::widgets::{
    ButtonKind, button, checkbox, chip, dialog_title, error_text, paragraph, tooltip,
};
use crate::actions::CloseOverlay;
use crate::logic::icons::{COLORS, ICONS};
use crate::logic::session_form::{
    Checked, Field, FieldError, FormInput, check, env_text, tags_text,
};
use crate::logic::tree::TreeData;
use crate::services::Services;

/// What the form tells its owner.
pub enum SessionFormEvent {
    /// Saved; `connect` for "Save and connect".
    Saved {
        id: SessionId,
        connect: bool,
    },
    Cancel,
}

/// How the form starts.
pub enum FormStart {
    /// A new session, optionally in a folder and prefilled from quick connect.
    New {
        folder: Option<FolderId>,
        host: Option<String>,
        port: u16,
        user: Option<String>,
    },
    /// Edit a saved session.
    Edit(SessionId),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AuthKind {
    Auto,
    Password,
    Key,
    Agent,
    KeyboardInteractive,
}

const AUTH_KINDS: [(AuthKind, &str); 5] = [
    (AuthKind::Auto, "Automatic"),
    (AuthKind::Password, "Password"),
    (AuthKind::Key, "Private key"),
    (AuthKind::Agent, "SSH agent"),
    (AuthKind::KeyboardInteractive, "Keyboard-interactive"),
];

/// Where a private key comes from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyFrom {
    Vault,
    File,
}

/// A key file read for storing in the vault (on save).
struct NewKey {
    name: String,
    kind: KeyKind,
    private_key: SecretString,
    public_key: String,
}

/// A saved secret: keep it, remove it, or replace it.
enum SecretChange {
    Keep,
    Remove,
    Set(SecretString),
}

impl SecretChange {
    fn resolve(self, old: Option<SecretString>) -> Option<SecretString> {
        match self {
            Self::Keep => old,
            Self::Remove => None,
            Self::Set(new) => Some(new),
        }
    }
}

enum AuthSpec {
    Auto,
    Agent,
    KeyboardInteractive,
    Password(SecretChange),
    VaultKey {
        new_key: Option<StoredKey>,
        passphrase: SecretChange,
    },
    FileKey {
        path: PathBuf,
        passphrase: SecretChange,
    },
}

/// Everything a save needs, moved into the vault edit (background thread).
struct SaveRequest {
    editing: Option<SessionId>,
    checked: Checked,
    folder: Option<FolderId>,
    city: Option<(String, Option<u32>)>,
    auth: AuthSpec,
    connection: ConnectionOptions,
    on_login: OnLogin,
    look: Look,
    keys: KeyOptions,
    icon: Option<String>,
    color: Option<RgbColor>,
    /// Jump hosts, first one first.
    jump: Vec<SessionId>,
    /// Proxy kind, address, user and password change.
    proxy: Option<ProxySpec>,
    files: shellf_core::FileOptions,
    status: shellf_core::StatusOptions,
}

/// The proxy part of a save.
struct ProxySpec {
    kind: shellf_core::ProxyType,
    host: String,
    port: u16,
    user: Option<String>,
    password: SecretChange,
}

/// What edit mode reads from the vault: the session without its secrets.
struct Seed {
    session: Option<Session>,
    has_password: bool,
    has_passphrase: bool,
    vault_key: Option<(KeyId, String)>,
    folders: Vec<(FolderId, String)>,
    /// Saved sessions that can be jump hosts (all but this one), by name.
    jump_choices: Vec<(SessionId, String)>,
    has_proxy_password: bool,
    /// Saved macros by name (spec F8: macro to run at start).
    macros: Vec<(shellf_core::MacroId, String)>,
}

fn read_seed(data: &VaultData, editing: Option<SessionId>) -> Seed {
    let folders = TreeData::from_vault(data).folder_choices();
    let mut jump_choices: Vec<(SessionId, String)> = data
        .sessions
        .iter()
        .filter(|s| Some(s.id) != editing)
        .map(|s| (s.id, s.name.clone()))
        .collect();
    jump_choices.sort_by_key(|(_, name)| name.to_lowercase());
    let mut macros: Vec<(shellf_core::MacroId, String)> =
        data.macros.iter().map(|m| (m.id, m.name.clone())).collect();
    macros.sort_by_key(|(_, name)| name.to_lowercase());
    let mut seed = Seed {
        macros,
        session: None,
        has_password: false,
        has_passphrase: false,
        vault_key: None,
        folders,
        jump_choices,
        has_proxy_password: false,
    };
    let Some(mut session) =
        editing.and_then(|id| data.sessions.iter().find(|s| s.id == id).cloned())
    else {
        return seed;
    };
    // Strip the secrets before the copy leaves the vault's thread.
    match &mut session.auth {
        Auth::Password { saved } => seed.has_password = saved.take().is_some(),
        Auth::Key {
            key, passphrase, ..
        } => {
            seed.has_passphrase = passphrase.take().is_some();
            if let KeyRef::Vault(id) = key {
                seed.vault_key = data
                    .keys
                    .iter()
                    .find(|k| k.id == *id)
                    .map(|k| (k.id, k.name.clone()));
            }
        }
        _ => {}
    }
    if let Some(proxy) = &mut session.network.proxy {
        seed.has_proxy_password = proxy.password.take().is_some();
    }
    seed.session = Some(session);
    seed
}

/// Applies a save to the vault. Returns the session's id.
fn apply_save(data: &mut VaultData, request: SaveRequest) -> Result<SessionId, String> {
    let SaveRequest {
        editing,
        checked,
        folder,
        city,
        auth,
        connection,
        on_login,
        look,
        keys,
        icon,
        color,
        jump,
        proxy,
        files,
        status,
    } = request;
    let index = match editing {
        Some(id) => Some(
            data.sessions
                .iter()
                .position(|s| s.id == id)
                .ok_or("This session was deleted meanwhile.")?,
        ),
        None => None,
    };
    let old_auth = index.map(|i| data.sessions[i].auth.clone());
    let (old_password, old_passphrase, old_key, old_use_agent) = match old_auth {
        Some(Auth::Password { saved }) => (saved, None, None, false),
        Some(Auth::Key {
            key,
            passphrase,
            use_agent,
        }) => (None, passphrase, Some(key), use_agent),
        _ => (None, None, None, false),
    };
    let auth = match auth {
        AuthSpec::Auto => Auth::Auto,
        AuthSpec::Agent => Auth::Agent,
        AuthSpec::KeyboardInteractive => Auth::KeyboardInteractive,
        AuthSpec::Password(change) => Auth::Password {
            saved: change.resolve(old_password),
        },
        AuthSpec::VaultKey {
            new_key,
            passphrase,
        } => {
            let key = match new_key {
                Some(stored) => {
                    let id = stored.id;
                    data.keys.push(stored);
                    KeyRef::Vault(id)
                }
                None => match old_key {
                    Some(KeyRef::Vault(id)) if data.keys.iter().any(|k| k.id == id) => {
                        KeyRef::Vault(id)
                    }
                    _ => return Err("Choose the key file to store in the vault.".into()),
                },
            };
            Auth::Key {
                key,
                // The form does not show this: an edit keeps it.
                use_agent: old_use_agent,
                passphrase: passphrase.resolve(old_passphrase),
            }
        }
        AuthSpec::FileKey { path, passphrase } => Auth::Key {
            key: KeyRef::File(path),
            use_agent: old_use_agent,
            passphrase: passphrase.resolve(old_passphrase),
        },
    };
    let old_proxy_password = index
        .and_then(|i| data.sessions[i].network.proxy.as_ref())
        .and_then(|p| p.password.clone());
    let proxy = proxy.map(|p| shellf_core::ProxySettings {
        kind: p.kind,
        host: p.host,
        port: p.port,
        user: p.user,
        password: p.password.resolve(old_proxy_password),
    });
    // Jump hosts that still exist, never the session itself.
    let jump: Vec<SessionId> = jump
        .into_iter()
        .filter(|j| Some(*j) != editing && data.sessions.iter().any(|s| s.id == *j))
        .collect();
    let old_location = index.map(|i| data.sessions[i].location.clone());
    let location = crate::logic::session_form::merge_location(old_location, checked.country, city);
    let session = match index {
        Some(i) => &mut data.sessions[i],
        None => {
            let session = Session::new("", checked.host.clone(), "", location.clone(), Auth::Auto);
            data.sessions.push(session);
            let last = data.sessions.len() - 1;
            &mut data.sessions[last]
        }
    };
    session.name = checked.name;
    session.host = checked.host;
    session.port = checked.port;
    session.user = checked.user;
    session.tags = checked.tags;
    session.folder = folder.filter(|f| data_has_folder(&data.folders, *f));
    session.location = location;
    session.auth = auth;
    session.icon = icon;
    session.color = color;
    session.connection = ConnectionOptions {
        connect_timeout_secs: checked.connect_timeout_secs,
        keepalive_secs: checked.keepalive_secs,
        ..connection
    };
    session.on_login = OnLogin {
        env: checked.env,
        ..on_login
    };
    session.look = Look {
        font_size: checked.font_size,
        scrollback_lines: checked.scrollback_lines,
        ..look
    };
    session.keys = keys;
    session.network = shellf_core::NetworkOptions { jump, proxy };
    session.files = files;
    session.status = shellf_core::StatusOptions {
        interval_secs: checked
            .status_interval_secs
            .unwrap_or(shellf_core::StatusOptions::DEFAULT_INTERVAL),
        ..status
    };
    Ok(session.id)
}

fn data_has_folder(folders: &[shellf_core::Folder], id: FolderId) -> bool {
    folders.iter().any(|f| f.id == id)
}

pub struct SessionForm {
    services: Rc<Services>,
    editing: Option<SessionId>,
    loaded: bool,
    name: Entity<TextField>,
    host: Entity<TextField>,
    port: Entity<TextField>,
    user: Entity<TextField>,
    tags: Entity<TextField>,
    country: Entity<PlacePicker>,
    city: Entity<PlacePicker>,
    password: Entity<TextField>,
    passphrase: Entity<TextField>,
    key_path: Entity<TextField>,
    connect_timeout: Entity<TextField>,
    keepalive: Entity<TextField>,
    status_interval: Entity<TextField>,
    command: Entity<TextField>,
    env: Entity<TextField>,
    font_size: Entity<TextField>,
    scrollback: Entity<TextField>,
    proxy_host: Entity<TextField>,
    proxy_port: Entity<TextField>,
    proxy_user: Entity<TextField>,
    proxy_password: Entity<TextField>,
    /// `None`: no proxy.
    proxy_kind: Option<shellf_core::ProxyType>,
    has_proxy_password: bool,
    jumps: Vec<SessionId>,
    jump_choices: Vec<(SessionId, String)>,
    macros: Vec<(shellf_core::MacroId, String)>,
    start_macro: Option<shellf_core::MacroId>,
    jump_list_open: bool,
    file_panel: shellf_core::FilePanel,
    follow_cwd: bool,
    status_enabled: bool,
    status_method: shellf_core::StatusMethod,
    auth: AuthKind,
    key_from: KeyFrom,
    show_password: bool,
    save_password: bool,
    save_passphrase: bool,
    has_password: bool,
    has_passphrase: bool,
    vault_key: Option<(KeyId, String)>,
    new_key: Option<NewKey>,
    key_note: Option<SharedString>,
    folder: Option<FolderId>,
    folders: Vec<(FolderId, String)>,
    folder_list_open: bool,
    advanced: bool,
    compression: bool,
    allow_legacy: bool,
    stay_open: bool,
    auto_reconnect: bool,
    theme_name: Option<String>,
    themes: Vec<String>,
    tab_color: Option<RgbColor>,
    cursor: Option<CursorStyle>,
    /// Highlight sets this session switches on or off (spec F12).
    highlight: shellf_core::HighlightChoice,
    backspace_ctrl_h: Option<bool>,
    right_click_paste: Option<bool>,
    icon: Option<String>,
    color: Option<RgbColor>,
    errors: Vec<FieldError>,
    save_error: Option<SharedString>,
    saving: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SessionFormEvent> for SessionForm {}

impl SessionForm {
    pub fn new(
        services: Rc<Services>,
        start: FormStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut tab = 0;
        let mut field = |cx: &mut Context<Self>, placeholder: &'static str, masked: bool| {
            tab += 1;
            let index = tab;
            cx.new(|cx| TextField::new(cx, placeholder, masked, index))
        };
        let name = field(cx, "Defaults to the host", false);
        let host = field(cx, "web-01 or 10.0.1.21", false);
        let port = field(cx, "22", false);
        let user = field(cx, "deploy", false);
        let country = cx.new(|cx| {
            PlacePicker::new(
                PlaceKind::Country,
                "Type to search, e.g. Germany",
                5,
                window,
                cx,
            )
        });
        let city = cx.new(|cx| {
            PlacePicker::new(
                PlaceKind::City(None),
                "Optional, e.g. Frankfurt",
                6,
                window,
                cx,
            )
        });
        tab = 6;
        let mut field = |cx: &mut Context<Self>, placeholder: &'static str, masked: bool| {
            tab += 1;
            let index = tab;
            cx.new(|cx| TextField::new(cx, placeholder, masked, index))
        };
        let tags = field(cx, "web, prod", false);
        let password = field(cx, "Password", true);
        let passphrase = field(cx, "Key passphrase", true);
        let key_path = field(cx, "C:\\Users\\you\\.ssh\\id_ed25519", false);
        let connect_timeout = field(cx, "15", false);
        let keepalive = field(cx, "30", false);
        let status_interval = field(cx, "60", false);
        let proxy_host = field(cx, "proxy.example.com", false);
        let proxy_port = field(cx, "8080 or 1080", false);
        let proxy_user = field(cx, "Optional", false);
        let proxy_password = field(cx, "Optional", true);
        let command = field(cx, "Login shell", false);
        let env = field(cx, "LANG=C.UTF-8; EDITOR=vim", false);
        let font_size = field(cx, "App setting", false);
        let scrollback = field(cx, "App setting", false);

        let mut subscriptions = Vec::new();
        for f in [&name, &host, &port, &user, &tags] {
            subscriptions.push(cx.subscribe_in(
                f,
                window,
                |this, _, event: &TextFieldEvent, _, cx| {
                    if *event == TextFieldEvent::Submitted {
                        this.save(true, cx);
                    }
                },
            ));
        }
        subscriptions.push(
            cx.subscribe(&country, |this, country, _: &PlaceChanged, cx| {
                let code = country.read(cx).selected().map(|p| p.country);
                this.city.update(cx, |c, cx| c.set_city_country(code, cx));
                cx.notify();
            }),
        );

        let themes = services
            .themes
            .borrow()
            .names()
            .map(str::to_string)
            .collect();
        let (editing, folder) = match &start {
            FormStart::Edit(id) => (Some(*id), None),
            FormStart::New { folder, .. } => (None, *folder),
        };
        if let FormStart::New {
            host: prefill_host,
            port: prefill_port,
            user: prefill_user,
            ..
        } = start
        {
            if let Some(h) = prefill_host {
                host.update(cx, |f, cx| f.set_text(&h, cx));
            }
            if prefill_port != 22 {
                port.update(cx, |f, cx| f.set_text(&prefill_port.to_string(), cx));
            }
            if let Some(u) = prefill_user {
                user.update(cx, |f, cx| f.set_text(&u, cx));
            }
        }
        let mut this = Self {
            services,
            editing,
            loaded: false,
            name,
            host,
            port,
            user,
            tags,
            country,
            city,
            password,
            passphrase,
            key_path,
            connect_timeout,
            keepalive,
            status_interval,
            command,
            env,
            font_size,
            scrollback,
            proxy_host,
            proxy_port,
            proxy_user,
            proxy_password,
            proxy_kind: None,
            has_proxy_password: false,
            jumps: Vec::new(),
            jump_choices: Vec::new(),
            macros: Vec::new(),
            start_macro: None,
            jump_list_open: false,
            file_panel: shellf_core::FilePanel::Sftp,
            follow_cwd: true,
            status_enabled: false,
            status_method: shellf_core::StatusMethod::Both,
            auth: AuthKind::Auto,
            key_from: KeyFrom::Vault,
            show_password: false,
            save_password: true,
            save_passphrase: false,
            has_password: false,
            has_passphrase: false,
            vault_key: None,
            new_key: None,
            key_note: None,
            folder,
            folders: Vec::new(),
            folder_list_open: false,
            advanced: false,
            compression: false,
            allow_legacy: false,
            stay_open: false,
            auto_reconnect: false,
            theme_name: None,
            themes,
            tab_color: None,
            cursor: None,
            highlight: Default::default(),
            backspace_ctrl_h: None,
            right_click_paste: None,
            icon: None,
            color: None,
            errors: Vec::new(),
            save_error: None,
            saving: false,
            _subscriptions: subscriptions,
        };
        this.load(window, cx);
        this
    }

    /// Reads the folder list (and in edit mode the session, without its secrets). The
    /// country and city lists are built off the UI thread too; the fields are filled only
    /// once both are ready, so showing a country name never waits on the UI thread.
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editing = self.editing;
        let read = self
            .services
            .read_vault(move |data| read_seed(data, editing), cx);
        let geo = cx.background_spawn(async { shellf_geo::preload() });
        cx.spawn_in(window, async move |this, cx| {
            geo.await;
            let Some(seed) = read.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| this.fill(seed, window, cx));
        })
        .detach();
    }

    fn fill(&mut self, seed: Seed, window: &mut Window, cx: &mut Context<Self>) {
        self.folders = seed.folders;
        self.jump_choices = seed.jump_choices;
        self.macros = seed.macros;
        self.has_proxy_password = seed.has_proxy_password;
        self.loaded = true;
        let Some(s) = seed.session else {
            if self.editing.is_some() {
                self.save_error = Some("This session no longer exists.".into());
            }
            let first = if self.host.read(cx).is_empty() {
                &self.host
            } else if self.user.read(cx).is_empty() {
                &self.user
            } else {
                &self.name
            };
            first.read(cx).focus(window);
            cx.notify();
            return;
        };
        let set = |field: &Entity<TextField>, text: &str, cx: &mut Context<Self>| {
            field.update(cx, |f, cx| f.set_text(text, cx));
        };
        set(&self.name, &s.name, cx);
        set(&self.host, &s.host, cx);
        if s.port != 22 {
            set(&self.port, &s.port.to_string(), cx);
        }
        set(&self.user, &s.user, cx);
        set(&self.tags, &tags_text(&s.tags), cx);
        let country = s.location.country;
        self.country.update(cx, |c, cx| c.set_country(country, cx));
        self.city.update(cx, |c, cx| {
            c.set_city_country(Some(country), cx);
            if let Some(name) = s.location.city.clone() {
                c.set_city(country, name, s.location.geonames_id, cx);
            }
        });
        self.folder = s.folder;
        self.has_password = seed.has_password;
        self.has_passphrase = seed.has_passphrase;
        self.save_passphrase = seed.has_passphrase;
        self.vault_key = seed.vault_key;
        self.auth = match &s.auth {
            Auth::Auto => AuthKind::Auto,
            Auth::Agent => AuthKind::Agent,
            Auth::KeyboardInteractive => AuthKind::KeyboardInteractive,
            Auth::Password { .. } => {
                self.save_password = seed.has_password;
                AuthKind::Password
            }
            Auth::Key { key, .. } => {
                match key {
                    KeyRef::Vault(_) => self.key_from = KeyFrom::Vault,
                    KeyRef::File(path) => {
                        self.key_from = KeyFrom::File;
                        set(&self.key_path, &path.to_string_lossy(), cx);
                    }
                }
                AuthKind::Key
            }
        };
        if let Some(secs) = s.connection.connect_timeout_secs {
            set(&self.connect_timeout, &secs.to_string(), cx);
        }
        if let Some(secs) = s.connection.keepalive_secs {
            set(&self.keepalive, &secs.to_string(), cx);
        }
        self.compression = s.connection.compression;
        self.allow_legacy = s.connection.allow_legacy;
        self.jumps = s.network.jump.clone();
        if let Some(proxy) = &s.network.proxy {
            self.proxy_kind = Some(proxy.kind);
            set(&self.proxy_host, &proxy.host, cx);
            set(&self.proxy_port, &proxy.port.to_string(), cx);
            if let Some(user) = &proxy.user {
                set(&self.proxy_user, user, cx);
            }
        }
        self.file_panel = s.files.panel;
        self.follow_cwd = s.files.follow_cwd;
        self.status_enabled = s.status.enabled;
        self.status_method = s.status.method;
        if s.status.interval_secs != shellf_core::StatusOptions::DEFAULT_INTERVAL {
            set(&self.status_interval, &s.status.interval().to_string(), cx);
        }
        if let Some(command) = &s.on_login.command {
            set(&self.command, command, cx);
        }
        self.stay_open = s.on_login.stay_open;
        self.start_macro = s.on_login.start_macro;
        set(&self.env, &env_text(&s.on_login.env), cx);
        self.theme_name = s.look.theme.clone();
        self.tab_color = s.look.tab_color;
        self.cursor = s.look.cursor;
        self.highlight = s.look.highlight.clone();
        if let Some(size) = s.look.font_size {
            set(&self.font_size, &size.to_string(), cx);
        }
        if let Some(lines) = s.look.scrollback_lines {
            set(&self.scrollback, &lines.to_string(), cx);
        }
        self.backspace_ctrl_h = s.keys.backspace_ctrl_h;
        self.right_click_paste = s.keys.right_click_paste;
        self.auto_reconnect = s.keys.auto_reconnect;
        self.icon = s.icon.clone();
        self.color = s.color;
        self.name.read(cx).focus(window);
        cx.notify();
    }

    /// Wipes every field (machine data and typed secrets): on close and on lock.
    pub fn wipe(&mut self, cx: &mut Context<Self>) {
        for field in [
            &self.name,
            &self.host,
            &self.port,
            &self.user,
            &self.tags,
            &self.password,
            &self.passphrase,
            &self.key_path,
            &self.connect_timeout,
            &self.keepalive,
            &self.status_interval,
            &self.command,
            &self.env,
            &self.font_size,
            &self.scrollback,
            &self.proxy_host,
            &self.proxy_port,
            &self.proxy_user,
            &self.proxy_password,
        ] {
            field.update(cx, |f, cx| f.clear(cx));
        }
        self.jumps.clear();
        self.jump_choices.clear();
        self.macros.clear();
        self.country.update(cx, |c, cx| c.clear(cx));
        self.city.update(cx, |c, cx| c.clear(cx));
        self.new_key = None;
        self.vault_key = None;
        self.folders.clear();
        cx.notify();
    }

    fn close_action(&mut self, _: &CloseOverlay, _: &mut Window, cx: &mut Context<Self>) {
        if self.folder_list_open {
            self.folder_list_open = false;
            cx.notify();
            return;
        }
        cx.emit(SessionFormEvent::Cancel);
    }

    /// "Choose key file…": reads the file on a background thread and checks it.
    fn pick_key_file(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Store in the vault".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let name = path
                .file_name()
                .map_or_else(|| "key".to_string(), |n| n.to_string_lossy().into_owned());
            let read = cx
                .background_spawn(async move {
                    let bytes = crate::logic::session_form::read_key_file(&path)?;
                    let text = Zeroizing::new(
                        String::from_utf8(bytes.to_vec())
                            .map_err(|_| "This is not a private key file.".to_string())?,
                    );
                    let info = shellf_ssh::key_info(&text).map_err(|e| e.to_string())?;
                    Ok::<_, String>((info, SecretString::new(text.to_string())))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match read {
                    Ok((info, private_key)) => {
                        this.key_note = Some(
                            format!(
                                "{name} ({:?}) will be stored in the vault when you save.{}",
                                info.kind,
                                if info.encrypted {
                                    " It has a passphrase."
                                } else {
                                    ""
                                }
                            )
                            .into(),
                        );
                        this.new_key = Some(NewKey {
                            name,
                            kind: info.kind,
                            private_key,
                            public_key: info.public_key,
                        });
                        this.errors.retain(|e| e.field != Field::Key);
                    }
                    Err(message) => {
                        this.key_note = None;
                        this.new_key = None;
                        this.errors.retain(|e| e.field != Field::Key);
                        this.errors.push(FieldError {
                            field: Field::Key,
                            message,
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn secret_change(
        field: &Entity<TextField>,
        save: bool,
        cx: &mut Context<Self>,
    ) -> SecretChange {
        if !save {
            field.update(cx, |f, cx| f.clear(cx));
            return SecretChange::Remove;
        }
        if field.read(cx).is_empty() {
            SecretChange::Keep
        } else {
            // A copy: the field keeps it until the save worked, so a failed save loses
            // nothing.
            SecretChange::Set(field.read(cx).copy_secret())
        }
    }

    fn save(&mut self, connect: bool, cx: &mut Context<Self>) {
        if self.saving || !self.loaded {
            return;
        }
        let country = self.country.read(cx).selected().map(|p| p.country);
        let checked = {
            let input = FormInput {
                name: self.name.read(cx).text(),
                host: self.host.read(cx).text(),
                port: self.port.read(cx).text(),
                user: self.user.read(cx).text(),
                country,
                tags: self.tags.read(cx).text(),
                connect_timeout: self.connect_timeout.read(cx).text(),
                keepalive: self.keepalive.read(cx).text(),
                status_interval: self.status_interval.read(cx).text(),
                env: self.env.read(cx).text(),
                font_size: self.font_size.read(cx).text(),
                scrollback: self.scrollback.read(cx).text(),
            };
            check(&input)
        };
        let mut errors = match &checked {
            Ok(_) => Vec::new(),
            Err(errors) => errors.clone(),
        };
        let proxy_target = match crate::logic::session_form::check_proxy(
            self.proxy_kind,
            self.proxy_host.read(cx).text(),
            self.proxy_port.read(cx).text(),
        ) {
            Ok(target) => target,
            Err(e) => {
                errors.push(e);
                None
            }
        };
        if self.auth == AuthKind::Key {
            match self.key_from {
                KeyFrom::Vault if self.new_key.is_none() && self.vault_key.is_none() => errors
                    .push(FieldError {
                        field: Field::Key,
                        message: "Choose the key file to store in the vault.".into(),
                    }),
                KeyFrom::File if self.key_path.read(cx).text().trim().is_empty() => {
                    errors.push(FieldError {
                        field: Field::Key,
                        message: "Type the path of your private key file.".into(),
                    })
                }
                _ => {}
            }
        }
        let advanced_error = errors.iter().any(|e| {
            matches!(
                e.field,
                Field::Key
                    | Field::ConnectTimeout
                    | Field::Keepalive
                    | Field::Env
                    | Field::FontSize
                    | Field::Scrollback
                    | Field::ProxyHost
                    | Field::ProxyPort
                    | Field::StatusInterval
            )
        });
        let invalid_country = errors.iter().any(|e| e.field == Field::Country);
        self.country
            .update(cx, |c, cx| c.set_invalid(invalid_country, cx));
        let checked = match checked {
            Ok(checked) if errors.is_empty() => checked,
            _ => {
                self.errors = errors;
                if advanced_error {
                    self.advanced = true;
                }
                cx.notify();
                return;
            }
        };
        self.errors.clear();
        let auth = match self.auth {
            AuthKind::Auto => AuthSpec::Auto,
            AuthKind::Agent => AuthSpec::Agent,
            AuthKind::KeyboardInteractive => AuthSpec::KeyboardInteractive,
            AuthKind::Password => {
                AuthSpec::Password(Self::secret_change(&self.password, self.save_password, cx))
            }
            AuthKind::Key => {
                let passphrase = Self::secret_change(&self.passphrase, self.save_passphrase, cx);
                match self.key_from {
                    KeyFrom::Vault => AuthSpec::VaultKey {
                        // A copy: the chosen key stays until the save worked.
                        new_key: self.new_key.as_ref().map(|k| StoredKey {
                            id: KeyId::new(),
                            name: k.name.clone(),
                            kind: k.kind,
                            private_key: k.private_key.clone(),
                            public_key: k.public_key.clone(),
                        }),
                        passphrase,
                    },
                    KeyFrom::File => AuthSpec::FileKey {
                        path: PathBuf::from(self.key_path.read(cx).text().trim().trim_matches('"')),
                        passphrase,
                    },
                }
            }
        };
        let command = self.command.read(cx).text().trim().to_string();
        let proxy = match (self.proxy_kind, proxy_target) {
            (Some(kind), Some((host, port))) => {
                let user = self.proxy_user.read(cx).text().trim().to_string();
                let password = if user.is_empty() {
                    self.proxy_password.update(cx, |f, cx| f.clear(cx));
                    SecretChange::Remove
                } else {
                    Self::secret_change(&self.proxy_password, true, cx)
                };
                Some(ProxySpec {
                    kind,
                    host,
                    port,
                    user: (!user.is_empty()).then_some(user),
                    password,
                })
            }
            _ => None,
        };
        let city = self
            .city
            .read(cx)
            .selected()
            .map(|p| (p.name.clone(), p.geonames_id));
        let request = SaveRequest {
            editing: self.editing,
            checked,
            folder: self.folder,
            city,
            auth,
            connection: ConnectionOptions {
                compression: self.compression,
                allow_legacy: self.allow_legacy,
                ..Default::default()
            },
            on_login: OnLogin {
                command: (!command.is_empty()).then_some(command),
                stay_open: self.stay_open,
                env: Vec::new(),
                start_macro: self.start_macro,
            },
            look: Look {
                theme: self.theme_name.clone(),
                tab_color: self.tab_color,
                cursor: self.cursor,
                highlight: self.highlight.clone(),
                ..Default::default()
            },
            keys: KeyOptions {
                backspace_ctrl_h: self.backspace_ctrl_h,
                right_click_paste: self.right_click_paste,
                auto_reconnect: self.auto_reconnect,
            },
            icon: self.icon.clone(),
            color: self.color,
            jump: self.jumps.clone(),
            proxy,
            files: shellf_core::FileOptions {
                panel: self.file_panel,
                follow_cwd: self.follow_cwd,
            },
            status: shellf_core::StatusOptions {
                enabled: self.status_enabled,
                method: self.status_method,
                ..Default::default()
            },
        };
        self.saving = true;
        self.save_error = None;
        cx.notify();
        let task = self
            .services
            .edit_vault(move |data| apply_save(data, request), cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                match result {
                    Ok(Ok(id)) => {
                        log::info!("a saved session was stored in the vault");
                        // Now in the vault: the form's copies go.
                        this.new_key = None;
                        this.password.update(cx, |f, cx| f.clear(cx));
                        this.passphrase.update(cx, |f, cx| f.clear(cx));
                        this.proxy_password.update(cx, |f, cx| f.clear(cx));
                        cx.emit(SessionFormEvent::Saved { id, connect });
                    }
                    Ok(Err(message)) | Err(message) => {
                        this.save_error = Some(message.into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn error_for(&self, field: Field) -> Option<String> {
        self.errors
            .iter()
            .find(|e| e.field == field)
            .map(|e| e.message.clone())
    }

    fn label(text: impl Into<SharedString>) -> gpui::Div {
        div()
            .text_size(px(theme::text::MD))
            .text_color(theme::text_muted())
            .child(text.into())
    }

    fn help(text: &'static str) -> gpui::Div {
        div()
            .text_size(px(theme::text::SM))
            .text_color(theme::text_disabled())
            .child(text)
    }

    /// A labelled field with an optional help line and error.
    fn row(
        label: &'static str,
        help: Option<&'static str>,
        body: impl IntoElement,
        error: Option<String>,
    ) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(Self::label(label))
            .child(body)
            .when_some(help, |d, h| d.child(Self::help(h)))
            .when_some(error, |d, e| d.child(error_text(e)))
    }

    fn section(title: &'static str) -> gpui::Div {
        div()
            .pt(px(6.))
            .text_size(px(theme::text::MD))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme::text())
            .child(title)
    }

    fn folder_label(&self) -> String {
        match self.folder {
            None => "Top level".to_string(),
            Some(id) => self
                .folders
                .iter()
                .find(|(f, _)| *f == id)
                .map_or_else(|| "Top level".to_string(), |(_, path)| path.clone()),
        }
    }

    fn render_folder(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut col = div().flex().flex_col().gap(px(2.)).child(
            div()
                .id("form-folder")
                .flex()
                .items_center()
                .justify_between()
                .h(px(32.))
                .px(px(8.))
                .rounded(px(theme::radius::MD))
                .border_1()
                .border_color(theme::border())
                .bg(theme::field_bg())
                .text_size(px(theme::text::MD))
                .cursor_pointer()
                .child(SharedString::from(self.folder_label()))
                .child(div().text_color(theme::text_muted()).child("\u{25BE}"))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.folder_list_open = !this.folder_list_open;
                    cx.notify();
                })),
        );
        if self.folder_list_open {
            let mut list = div()
                .id("form-folder-list")
                .flex()
                .flex_col()
                .max_h(px(200.))
                .overflow_y_scroll()
                .p(px(4.))
                .rounded(px(theme::radius::MD))
                .border_1()
                .border_color(theme::border())
                .bg(theme::field_bg());
            let choices = std::iter::once((None, "Top level".to_string())).chain(
                self.folders
                    .iter()
                    .map(|(id, path)| (Some(*id), path.clone())),
            );
            for (i, (id, path)) in choices.enumerate() {
                let selected = self.folder == id;
                list = list.child(
                    div()
                        .id(("folder-choice", i))
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(theme::radius::MD))
                        .text_size(px(theme::text::MD))
                        .cursor_pointer()
                        .when(selected, |d| d.bg(theme::accent_soft()))
                        .hover(|s| s.bg(theme::hover()))
                        .child(SharedString::from(path))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.folder = id;
                            this.folder_list_open = false;
                            cx.notify();
                        })),
                );
            }
            col = col.child(list);
        }
        col
    }

    fn render_jumps(&self, cx: &mut Context<Self>) -> gpui::Div {
        let name_of = |id: SessionId| {
            self.jump_choices
                .iter()
                .find(|(c, _)| *c == id)
                .map_or_else(|| "(deleted session)".to_string(), |(_, n)| n.clone())
        };
        let mut col = div().flex().flex_col().gap(px(4.));
        for (i, id) in self.jumps.iter().copied().enumerate() {
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(theme::text::MD))
                    .child(SharedString::from(format!("{}. {}", i + 1, name_of(id))))
                    .child(chip(
                        ("jump-remove", i),
                        "Remove",
                        false,
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if i < this.jumps.len() {
                                this.jumps.remove(i);
                            }
                            cx.notify();
                        }),
                    )),
            );
        }
        col = col.child(div().flex().child(chip(
            "jump-add",
            "Add jump host \u{25BE}",
            self.jump_list_open,
            cx.listener(|this, _: &ClickEvent, _, cx| {
                this.jump_list_open = !this.jump_list_open;
                cx.notify();
            }),
        )));
        if self.jump_list_open {
            let mut list = div()
                .id("form-jump-list")
                .flex()
                .flex_col()
                .max_h(px(200.))
                .overflow_y_scroll()
                .p(px(4.))
                .rounded(px(theme::radius::MD))
                .border_1()
                .border_color(theme::border())
                .bg(theme::field_bg());
            let free: Vec<_> = self
                .jump_choices
                .iter()
                .filter(|(id, _)| !self.jumps.contains(id))
                .cloned()
                .collect();
            if free.is_empty() {
                list = list.child(Self::help("No other saved sessions."));
            }
            for (i, (id, name)) in free.into_iter().enumerate() {
                list = list.child(
                    div()
                        .id(("jump-choice", i))
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(theme::radius::MD))
                        .text_size(px(theme::text::MD))
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::hover()))
                        .child(SharedString::from(name))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.jumps.push(id);
                            this.jump_list_open = false;
                            cx.notify();
                        })),
                );
            }
            col = col.child(list);
        }
        col
    }

    fn render_auth(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut chips = div().flex().flex_wrap().gap(px(6.));
        for (kind, label) in AUTH_KINDS {
            chips = chips.child(chip(
                SharedString::from(format!("auth-{label}")),
                label,
                self.auth == kind,
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.auth = kind;
                    cx.notify();
                }),
            ));
        }
        let hint = match self.auth {
            AuthKind::Auto => {
                "Tries your SSH agent, then your key files, then asks for a password."
            }
            AuthKind::Password => "Logs in with a password, saved in the vault or asked each time.",
            AuthKind::Key => "Logs in with a private key.",
            AuthKind::Agent => "Uses keys from the Windows OpenSSH agent or Pageant.",
            AuthKind::KeyboardInteractive => {
                "The server asks its own questions, for example a one-time code."
            }
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(Self::label("How to log in"))
            .child(chips)
            .child(Self::help(hint))
    }

    fn render_auth_details(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut d = div().flex().flex_col().gap(px(10.));
        match self.auth {
            AuthKind::Password => {
                d = d.child(checkbox(
                    "save-password",
                    self.save_password,
                    "Save password in the vault",
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.save_password = !this.save_password;
                        cx.notify();
                    }),
                ));
                if self.save_password {
                    let placeholder_note = if self.has_password {
                        "A password is saved. Type a new one to replace it, or leave this empty."
                    } else {
                        "shellf logs in with it straight away. Leave it empty to be asked."
                    };
                    d = d.child(Self::row(
                        "Password",
                        Some(placeholder_note),
                        div()
                            .flex()
                            .gap(px(8.))
                            .items_center()
                            .child(div().flex_1().min_w(px(0.)).child(self.password.clone()))
                            .child(button(
                                "password-show",
                                if self.show_password { "Hide" } else { "Show" },
                                ButtonKind::Normal,
                                true,
                                cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.show_password = !this.show_password;
                                    let masked = !this.show_password;
                                    this.password.update(cx, |f, cx| f.set_masked(masked, cx));
                                    cx.notify();
                                }),
                            )),
                        None,
                    ));
                } else if self.has_password {
                    d = d.child(paragraph(
                        "The saved password will be removed when you save. shellf then asks \
                         for it at every connect.",
                    ));
                } else {
                    d = d.child(Self::help("shellf asks for the password at every connect."));
                }
            }
            AuthKind::Key => {
                let mut from = div().flex().gap(px(6.));
                for (kind, label) in [
                    (KeyFrom::Vault, "Stored in the vault"),
                    (KeyFrom::File, "Key file on disk"),
                ] {
                    from = from.child(chip(
                        SharedString::from(format!("key-from-{label}")),
                        label,
                        self.key_from == kind,
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.key_from = kind;
                            cx.notify();
                        }),
                    ));
                }
                d = d.child(from);
                let key_error = self.error_for(Field::Key);
                match self.key_from {
                    KeyFrom::Vault => {
                        let current = match (&self.new_key, &self.vault_key) {
                            (Some(_), _) => self.key_note.clone(),
                            (None, Some((_, name))) => Some(format!("Stored key: {name}").into()),
                            (None, None) => None,
                        };
                        d = d.child(Self::row(
                            "Private key",
                            Some(
                                "The key is copied into the encrypted vault; you can delete \
                                 the file afterwards.",
                            ),
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(10.))
                                .child(button(
                                    "key-pick",
                                    "Choose key file\u{2026}",
                                    ButtonKind::Normal,
                                    true,
                                    cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.pick_key_file(cx)
                                    }),
                                ))
                                .when_some(current, |d, c| {
                                    d.child(div().text_size(px(theme::text::MD)).child(c))
                                }),
                            key_error,
                        ));
                    }
                    KeyFrom::File => {
                        d = d.child(Self::row(
                            "Private key file",
                            Some("The file stays where it is; shellf reads it at each connect."),
                            self.key_path.clone(),
                            key_error,
                        ));
                    }
                }
                d = d.child(checkbox(
                    "save-passphrase",
                    self.save_passphrase,
                    "Save passphrase in the vault",
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.save_passphrase = !this.save_passphrase;
                        cx.notify();
                    }),
                ));
                if self.save_passphrase {
                    d = d.child(Self::row(
                        "Passphrase",
                        Some(if self.has_passphrase {
                            "A passphrase is saved. Type a new one to replace it, or leave this empty."
                        } else {
                            "Only if the key has one."
                        }),
                        self.passphrase.clone(),
                        None,
                    ));
                }
            }
            _ => {}
        }
        d
    }

    /// "Macro to run at start": None or one saved macro (spec F8).
    fn macro_chips(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut row = div().flex().flex_wrap().gap(px(6.)).child(chip(
            "start-macro-none",
            "None",
            self.start_macro.is_none(),
            cx.listener(|this, _: &ClickEvent, _, cx| {
                this.start_macro = None;
                cx.notify();
            }),
        ));
        let mut known = self.start_macro.is_none();
        for (i, (id, name)) in self.macros.iter().enumerate() {
            let id = *id;
            known |= self.start_macro == Some(id);
            row = row.child(chip(
                ("start-macro", i),
                SharedString::from(name.clone()),
                self.start_macro == Some(id),
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.start_macro = Some(id);
                    cx.notify();
                }),
            ));
        }
        if !known {
            row = row.child(chip(
                "start-macro-deleted",
                "(deleted macro)",
                true,
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.start_macro = None;
                    cx.notify();
                }),
            ));
        }
        row
    }

    fn option_chips<T: Copy + PartialEq + 'static>(
        &self,
        id: &'static str,
        current: T,
        choices: &[(T, &'static str)],
        set: fn(&mut Self, T),
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut row = div().flex().flex_wrap().gap(px(6.));
        for (value, label) in choices.iter().copied() {
            row = row.child(chip(
                SharedString::from(format!("{id}-{label}")),
                label,
                current == value,
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    set(this, value);
                    cx.notify();
                }),
            ));
        }
        row
    }

    fn color_chips(
        &self,
        id: &'static str,
        current: Option<RgbColor>,
        none_label: &'static str,
        set: fn(&mut Self, Option<RgbColor>),
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(chip(
                SharedString::from(format!("{id}-none")),
                none_label,
                current.is_none(),
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    set(this, None);
                    cx.notify();
                }),
            ));
        for (name, color) in COLORS {
            let selected = current == Some(color);
            row = row.child(
                div()
                    .id(SharedString::from(format!("{id}-{name}")))
                    .size(px(22.))
                    .rounded(px(theme::radius::LG))
                    .border_2()
                    .border_color(if selected {
                        theme::text()
                    } else {
                        gpui::transparent_black().into()
                    })
                    .bg(gpui::rgb(color.to_u32()))
                    .cursor_pointer()
                    .tooltip(tooltip(name))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        set(this, Some(color));
                        cx.notify();
                    })),
            );
        }
        row
    }

    fn render_icons(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut row = div().flex().flex_wrap().gap(px(6.));
        for (i, (name, glyph)) in ICONS.iter().copied().enumerate() {
            let selected = self.icon.as_deref() == Some(name) || (self.icon.is_none() && i == 0);
            row = row.child(
                div()
                    .id(("icon", i))
                    .size(px(30.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(theme::radius::LG))
                    .border_1()
                    .border_color(if selected {
                        theme::accent()
                    } else {
                        theme::border()
                    })
                    .text_size(px(theme::text::LG))
                    .when_some(self.color, |d, c| d.text_color(gpui::rgb(c.to_u32())))
                    .cursor_pointer()
                    .child(glyph)
                    .tooltip(tooltip(name))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.icon = (i != 0).then(|| name.to_string());
                        cx.notify();
                    })),
            );
        }
        row
    }

    fn render_advanced(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut themes = div().flex().flex_wrap().gap(px(6.)).child(chip(
            "theme-inherit",
            "Inherit",
            self.theme_name.is_none(),
            cx.listener(|this, _: &ClickEvent, _, cx| {
                this.theme_name = None;
                cx.notify();
            }),
        ));
        for (i, name) in self.themes.iter().enumerate() {
            let value = name.clone();
            themes = themes.child(chip(
                ("theme", i),
                SharedString::from(name.clone()),
                self.theme_name.as_deref() == Some(name.as_str()),
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.theme_name = Some(value.clone());
                    cx.notify();
                }),
            ));
        }
        let toggle = |id: &'static str,
                      on: bool,
                      label: &'static str,
                      flip: fn(&mut Self),
                      cx: &mut Context<Self>| {
            checkbox(
                id,
                on,
                label,
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    flip(this);
                    cx.notify();
                }),
            )
        };
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .when(
                matches!(self.auth, AuthKind::Password | AuthKind::Key),
                |d| {
                    d.child(Self::section("Auth"))
                        .child(self.render_auth_details(cx))
                },
            )
            .child(Self::section("Connection"))
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(div().flex_1().min_w(px(0.)).child(Self::row(
                        "Connect timeout (seconds)",
                        Some("How long to wait for the server. Empty: 15."),
                        self.connect_timeout.clone(),
                        self.error_for(Field::ConnectTimeout),
                    )))
                    .child(div().flex_1().min_w(px(0.)).child(Self::row(
                        "Keepalive (seconds)",
                        Some("Keeps idle connections open. Empty: 30; 0 turns it off."),
                        self.keepalive.clone(),
                        self.error_for(Field::Keepalive),
                    ))),
            )
            .child(toggle(
                "compression",
                self.compression,
                "Compression",
                |t| t.compression = !t.compression,
                cx,
            ))
            .child(Self::help("Helps on slow links; costs a little CPU."))
            .child(toggle(
                "allow-legacy",
                self.allow_legacy,
                "Allow old algorithms",
                |t| t.allow_legacy = !t.allow_legacy,
                cx,
            ))
            .when(self.allow_legacy, |d| {
                d.child(
                    div()
                        .text_size(px(theme::text::MD))
                        .text_color(theme::warning())
                        .child(
                            "Old algorithms (SHA-1, CBC ciphers) are weaker. Use this only for old \
                     devices that cannot do better.",
                        ),
                )
            })
            .child(Self::label("Jump hosts"))
            .child(self.render_jumps(cx))
            .child(Self::help(
                "Reach this server through other saved sessions, first one first (like \
                 ProxyJump). Each uses its own login.",
            ))
            .child(Self::label("Proxy"))
            .child(self.option_chips(
                "proxy",
                self.proxy_kind,
                &[
                    (None, "None"),
                    (Some(shellf_core::ProxyType::Http), "HTTP"),
                    (Some(shellf_core::ProxyType::Socks4), "SOCKS4"),
                    (Some(shellf_core::ProxyType::Socks5), "SOCKS5"),
                ],
                |t, v| t.proxy_kind = v,
                cx,
            ))
            .child(Self::help(
                "Connect to the first server through a proxy. The password is kept in the vault.",
            ))
            .when(self.proxy_kind.is_some(), |d| {
                d.child(
                    div()
                        .flex()
                        .gap(px(10.))
                        .child(div().flex_1().min_w(px(0.)).child(Self::row(
                            "Proxy host",
                            None,
                            self.proxy_host.clone(),
                            self.error_for(Field::ProxyHost),
                        )))
                        .child(div().w(px(120.)).child(Self::row(
                            "Proxy port",
                            None,
                            self.proxy_port.clone(),
                            self.error_for(Field::ProxyPort),
                        ))),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(10.))
                        .child(div().flex_1().min_w(px(0.)).child(Self::row(
                            "Proxy user",
                            Some("Empty: no login. SOCKS4 sends only the user."),
                            self.proxy_user.clone(),
                            None,
                        )))
                        .child(div().flex_1().min_w(px(0.)).child(Self::row(
                            "Proxy password",
                            if self.has_proxy_password {
                                Some("Saved. Type a new one to replace it.")
                            } else {
                                None
                            },
                            self.proxy_password.clone(),
                            None,
                        ))),
                )
            })
            .child(Self::section("On login"))
            .child(Self::row(
                "Run a command",
                Some("Runs instead of the login shell, for example htop. Empty: login shell."),
                self.command.clone(),
                None,
            ))
            .child(toggle(
                "stay-open",
                self.stay_open,
                "Stay open after the command ends (open a shell)",
                |t| t.stay_open = !t.stay_open,
                cx,
            ))
            .child(Self::row(
                "Environment variables",
                Some("NAME=value, separated by ;. Servers ignore names they do not allow."),
                self.env.clone(),
                self.error_for(Field::Env),
            ))
            .child(Self::label("Macro to run at start"))
            .child(self.macro_chips(cx))
            .child(Self::help(
                "Runs in this tab once the shell is ready, also after a reconnect. \
                 Make macros with Macros in the title bar (Ctrl+Shift+O).",
            ))
            .child(Self::section("Files"))
            .child(Self::label("File panel"))
            .child(self.option_chips(
                "file-panel",
                self.file_panel,
                &[
                    (shellf_core::FilePanel::Sftp, "SFTP"),
                    (shellf_core::FilePanel::Scp, "SCP"),
                    (shellf_core::FilePanel::Off, "Off"),
                ],
                |t, v| t.file_panel = v,
                cx,
            ))
            .child(Self::help(
                "The file list beside the terminal. SCP works like SFTP for now.",
            ))
            .child(toggle(
                "follow-cwd",
                self.follow_cwd,
                "Follow terminal folder",
                |t| t.follow_cwd = !t.follow_cwd,
                cx,
            ))
            .child(Self::help(
                "The file panel opens the folder you cd to (the shell must report it: OSC 7, or \
                 the user@host: folder title that Debian and Ubuntu set).",
            ))
            .child(Self::section("Status"))
            .child(toggle(
                "status-enabled",
                self.status_enabled,
                "Check whether this machine is online",
                |t| t.status_enabled = !t.status_enabled,
                cx,
            ))
            .child(Self::help(
                "Off by default: when on, shellf pings the machine and tries its SSH port \
                 every interval while unlocked. Behind a jump host it is checked through the \
                 jump host's open session.",
            ))
            .child(Self::label("Check by"))
            .child(self.option_chips(
                "status-method",
                self.status_method,
                &[
                    (shellf_core::StatusMethod::Both, "Ping and SSH port"),
                    (shellf_core::StatusMethod::Ping, "Ping"),
                    (shellf_core::StatusMethod::Port, "SSH port"),
                ],
                |t, v| t.status_method = v,
                cx,
            ))
            .child(Self::row(
                "Interval (seconds)",
                Some("Empty: 60. At least 10."),
                self.status_interval.clone(),
                self.error_for(Field::StatusInterval),
            ))
            .child(Self::section("Look"))
            .child(Self::row(
                "Theme",
                Some("Inherit uses the folder's theme, then Settings."),
                themes,
                None,
            ))
            .child(Self::row(
                "Tab border colour",
                Some("A coloured line on this session's tab."),
                self.color_chips(
                    "tab-color",
                    self.tab_color,
                    "Inherit",
                    |t, c| t.tab_color = c,
                    cx,
                ),
                None,
            ))
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(div().flex_1().min_w(px(0.)).child(Self::row(
                        "Font size",
                        Some("Points. Empty: the Settings value."),
                        self.font_size.clone(),
                        self.error_for(Field::FontSize),
                    )))
                    .child(div().flex_1().min_w(px(0.)).child(Self::row(
                        "Scrollback (lines)",
                        Some("Empty: the Settings value."),
                        self.scrollback.clone(),
                        self.error_for(Field::Scrollback),
                    ))),
            )
            .child(Self::row(
                "Cursor",
                Some("The shape the cursor starts with."),
                self.option_chips(
                    "cursor",
                    self.cursor,
                    &[
                        (None, "App setting"),
                        (Some(CursorStyle::Block), "Block"),
                        (Some(CursorStyle::Bar), "Bar"),
                        (Some(CursorStyle::Underline), "Underline"),
                    ],
                    |t, v| t.cursor = v,
                    cx,
                ),
                None,
            ))
            .child(Self::row(
                "Highlight rule sets",
                Some("Inherit uses the folder's choice, then Settings → Highlighting."),
                super::highlight_editor::highlight_choice(
                    "session-highlight",
                    &self.services.highlight_set_names(),
                    &self.highlight,
                    |t: &mut Self, id, v| t.highlight.set(id, v),
                    cx,
                ),
                None,
            ))
            .child(Self::section("Keys"))
            .child(Self::row(
                "Backspace sends",
                Some("Change this only if Backspace prints ^H or ^? on this server."),
                self.option_chips(
                    "backspace",
                    self.backspace_ctrl_h,
                    &[
                        (None, "App setting"),
                        (Some(false), "DEL (^?)"),
                        (Some(true), "Ctrl+H (^H)"),
                    ],
                    |t, v| t.backspace_ctrl_h = v,
                    cx,
                ),
                None,
            ))
            .child(Self::row(
                "Right-click",
                Some("Copy the selection, or paste when nothing is selected."),
                self.option_chips(
                    "right-click",
                    self.right_click_paste,
                    &[
                        (None, "App setting"),
                        (Some(true), "Copy and paste"),
                        (Some(false), "Off"),
                    ],
                    |t, v| t.right_click_paste = v,
                    cx,
                ),
                None,
            ))
            .child(toggle(
                "auto-reconnect",
                self.auto_reconnect,
                "Reconnect by itself when the connection drops",
                |t| t.auto_reconnect = !t.auto_reconnect,
                cx,
            ))
            .child(Self::help(
                "Tries again after 2, 5, 10, 30 and 60 seconds, then every minute. Esc stops it.",
            ))
    }
}

impl Render for SessionForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = if self.editing.is_some() {
            "Edit session"
        } else {
            "New session"
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(dialog_title(title))
            .when(!self.loaded, |d| d.child(paragraph("Loading\u{2026}")))
            .child(Self::row("Name", None, self.name.clone(), None))
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(div().flex_1().min_w(px(0.)).child(Self::row(
                        "Host",
                        None,
                        self.host.clone(),
                        self.error_for(Field::Host),
                    )))
                    .child(div().w(px(90.)).child(Self::row(
                        "Port",
                        None,
                        self.port.clone(),
                        self.error_for(Field::Port),
                    ))),
            )
            .child(Self::row(
                "Username",
                None,
                self.user.clone(),
                self.error_for(Field::User),
            ))
            .child(self.render_auth(cx))
            .when(
                matches!(self.auth, AuthKind::Password | AuthKind::Key) && !self.advanced,
                |d| d.child(self.render_auth_details(cx)),
            )
            .child(Self::row("Folder", None, self.render_folder(cx), None))
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(div().flex_1().min_w(px(0.)).child(Self::row(
                        "Country (required)",
                        Some("Where the server is; used by the map."),
                        self.country.clone(),
                        self.error_for(Field::Country),
                    )))
                    .child(div().flex_1().min_w(px(0.)).child(Self::row(
                        "City",
                        Some("Optional, searched in that country."),
                        self.city.clone(),
                        None,
                    ))),
            )
            .child(Self::row(
                "Tags",
                Some("Separate with commas. The sidebar search finds them."),
                self.tags.clone(),
                None,
            ))
            .child(Self::row("Icon", None, self.render_icons(cx), None))
            .child(Self::row(
                "Colour",
                None,
                self.color_chips("color", self.color, "None", |t, c| t.color = c, cx),
                None,
            ))
            .child(
                div()
                    .id("advanced-toggle")
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .cursor_pointer()
                    .text_size(px(theme::text::MD))
                    .text_color(theme::border_focus())
                    .child(if self.advanced {
                        "\u{25BE} Advanced"
                    } else {
                        "\u{25B8} Advanced"
                    })
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.advanced = !this.advanced;
                        cx.notify();
                    })),
            )
            .when(self.advanced, |d| d.child(self.render_advanced(cx)))
            .when_some(self.save_error.clone(), |d, e| d.child(error_text(e)))
            .when(!self.errors.is_empty(), |d| {
                d.child(error_text("Some fields need a look (marked in red above)."))
            });
        let ready = self.loaded && !self.saving;
        div()
            .id("session-form")
            .key_context("Overlay")
            .on_action(cx.listener(Self::close_action))
            .w(px(620.))
            .max_w(gpui::relative(0.94))
            .max_h(relative(0.92))
            .flex()
            .flex_col()
            .rounded(px(theme::radius::LG))
            .bg(theme::surface())
            .border_1()
            .border_color(theme::border())
            .text_color(theme::text())
            .child(
                div()
                    .id("session-form-scroll")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .p(px(20.))
                    .child(body),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .gap(px(10.))
                    .p(px(14.))
                    .border_t_1()
                    .border_color(theme::border())
                    .child(button(
                        "form-cancel",
                        "Cancel",
                        ButtonKind::Normal,
                        true,
                        cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(SessionFormEvent::Cancel)),
                    ))
                    .child(button(
                        "form-save",
                        "Save",
                        ButtonKind::Normal,
                        ready,
                        cx.listener(|this, _: &ClickEvent, _, cx| this.save(false, cx)),
                    ))
                    .child(button(
                        "form-save-connect",
                        if self.saving {
                            "Saving\u{2026}"
                        } else {
                            "Save and connect"
                        },
                        ButtonKind::Primary,
                        ready,
                        cx.listener(|this, _: &ClickEvent, _, cx| this.save(true, cx)),
                    )),
            )
    }
}
