mod theme;

pub use theme::ink_on;
use theme::parse_palette;

use std::{
    collections::BTreeMap,
    env, fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use egui::{Color32, Key, Modifiers};
use serde::Deserialize;

use crate::commands::{Action, Command, Commands};

const DEFAULT_CONFIG: &str = include_str!("../../assets/defaults/config.toml");
const DEFAULT_COLOR: &str = include_str!("../../assets/defaults/color.toml");

#[derive(PartialEq)]
struct Chord {
    key: Key,
    ctrl: bool,
    alt: bool,
    shift: bool,
    super_key: bool,
}

impl Chord {
    fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('+').map(str::trim);
        let key = parts.next_back()?;
        let key = match key.to_ascii_lowercase().as_str() {
            "return" => Some(Key::Enter),
            "esc" => Some(Key::Escape),
            _ => Key::from_name(key).or_else(|| {
                Key::ALL
                    .iter()
                    .copied()
                    .find(|candidate| candidate.name().eq_ignore_ascii_case(key))
            }),
        }?;
        let mut chord = Self {
            key,
            ctrl: false,
            alt: false,
            shift: false,
            super_key: false,
        };
        for modifier in parts {
            match modifier.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => chord.ctrl = true,
                "alt" => chord.alt = true,
                "shift" => chord.shift = true,
                "mod" | "super" | "meta" => chord.super_key = true,
                _ => return None,
            }
        }
        Some(chord)
    }

    fn matches(&self, key: Key, modifiers: Modifiers) -> bool {
        self.key == key
            && self.ctrl == modifiers.ctrl
            && self.alt == modifiers.alt
            && self.shift == modifiers.shift
            && self.super_key == modifiers.mac_cmd
    }
}

struct Binding {
    chord: Chord,
    label: String,
    command: Command,
    repeat: bool,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Bind {
    Simple(String),
    Detailed(BindOptions),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BindOptions {
    action: String,
    #[serde(default)]
    repeat: bool,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Config {
    #[serde(alias = "keybindings")]
    keybinds: BTreeMap<String, Bind>,
    #[serde(rename = "cmdline-keybinds")]
    cmdline_keybinds: Option<BTreeMap<String, Bind>>,
    #[serde(rename = "toolbar-keybinds")]
    toolbar_keybinds: Option<BTreeMap<String, Bind>>,
    #[serde(rename = "menu-keybinds")]
    menu_keybinds: Option<BTreeMap<String, Bind>>,
    #[serde(rename = "dialog-keybinds")]
    dialog_keybinds: Option<BTreeMap<String, Bind>>,
    commands: BTreeMap<String, String>,
    // Accept older command configs that still contain a palette section.
    #[serde(rename = "colors")]
    _legacy_colors: Option<toml::Table>,
}

pub struct Shortcuts(Vec<Binding>);

impl Shortcuts {
    fn parse(bindings: BTreeMap<String, Bind>, commands: &Commands) -> Result<Self, String> {
        let mut parsed = Vec::new();
        for (label, bind) in bindings {
            let chord = Chord::parse(&label).ok_or_else(|| format!("Invalid shortcut: {label}"))?;
            if let Some(existing) = parsed
                .iter()
                .find(|binding: &&Binding| binding.chord == chord)
            {
                return Err(format!(
                    "Duplicate shortcut: {label:?} matches {:?}",
                    existing.label
                ));
            }
            let (action, repeat) = match bind {
                Bind::Simple(action) => (action, false),
                Bind::Detailed(options) => (options.action, options.repeat),
            };
            let command = commands
                .for_binding(&action)
                .map_err(|error| format!("Shortcut {label:?}: {error}"))?;
            parsed.push(Binding {
                chord,
                label,
                command,
                repeat,
            });
        }
        Ok(Self(parsed))
    }

    pub fn command(&self, key: Key, modifiers: Modifiers, repeat: bool) -> Option<&Command> {
        self.0
            .iter()
            .find(|binding| binding.chord.matches(key, modifiers) && (!repeat || binding.repeat))
            .map(|binding| &binding.command)
    }

    pub fn label(&self, action: Action) -> Option<&str> {
        self.0
            .iter()
            .find(|binding| binding.command.button_action() == Some(action))
            .map(|binding| binding.label.as_str())
    }
}

pub fn config_dir() -> Option<PathBuf> {
    env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            env::var_os("HOME")
                .map(PathBuf::from)
                .map(|path| path.join(".config"))
        })
        .map(|path| path.join("rimg"))
}

pub struct Keymaps {
    pub editor: Arc<Shortcuts>,
    pub cmdline: Arc<Shortcuts>,
    pub toolbar: Arc<Shortcuts>,
    pub menu: Arc<Shortcuts>,
    pub dialog: Arc<Shortcuts>,
}

pub struct Settings {
    pub keys: Keymaps,
    pub commands: Commands,
    palette: [Color32; 6],
}

impl Default for Settings {
    fn default() -> Self {
        Self::from_sources(DEFAULT_CONFIG, DEFAULT_COLOR)
            .expect("included Rimg defaults must be valid")
    }
}

fn parse_commands(config: &str) -> Result<(Commands, Keymaps), String> {
    let config: Config = toml::from_str(config).map_err(|error| format!("config.toml: {error}"))?;
    let commands = Commands::from_aliases(config.commands)
        .map_err(|error| format!("config.toml [commands]: {error}"))?;
    let parse = |section, binds| {
        Shortcuts::parse(binds, &commands)
            .map_err(|error| format!("config.toml [{section}]: {error}"))
    };
    let editor = Arc::new(parse("keybinds", config.keybinds)?);
    // Read legacy sections as overrides until the user adopts the unified table.
    let legacy = |section, binds: Option<BTreeMap<String, Bind>>| match binds {
        Some(binds) => parse(section, binds).map(Arc::new),
        None => Ok(editor.clone()),
    };
    let keys = Keymaps {
        cmdline: legacy("cmdline-keybinds", config.cmdline_keybinds)?,
        toolbar: legacy("toolbar-keybinds", config.toolbar_keybinds)?,
        menu: legacy("menu-keybinds", config.menu_keybinds)?,
        dialog: legacy("dialog-keybinds", config.dialog_keybinds)?,
        editor,
    };
    Ok((commands, keys))
}

struct SettingsUpdate {
    commands: Result<(Commands, Keymaps), String>,
    palette: Result<[Color32; 6], String>,
}

impl Settings {
    fn from_sources(config: &str, colors: &str) -> Result<Self, String> {
        let (commands, keys) = parse_commands(config)?;
        Ok(Self {
            keys,
            commands,
            palette: parse_palette(colors)?,
        })
    }

    pub fn reload(&mut self, dir: &Path) -> Option<String> {
        let install_error = install_defaults(dir).err();
        self.update(SettingsFiles::read(dir).resolve())
            .or(install_error)
    }

    fn update(&mut self, update: SettingsUpdate) -> Option<String> {
        let mut errors = Vec::new();
        match update.commands {
            Ok((commands, keys)) => {
                self.commands = commands;
                self.keys = keys;
            }
            Err(error) => errors.push(error),
        }
        match update.palette {
            Ok(palette) => self.palette = palette,
            Err(error) => errors.push(error),
        }
        (!errors.is_empty()).then(|| errors.join("\n"))
    }

    pub fn canvas(&self) -> Color32 {
        self.palette[5]
    }
}

pub fn install_defaults(dir: &Path) -> Result<(), String> {
    let install = |path: &Path, contents: &str| -> std::io::Result<()> {
        let mut temporary = tempfile::NamedTempFile::new_in(dir)?;
        temporary.write_all(contents.as_bytes())?;
        match temporary.persist_noclobber(path) {
            Ok(_) => Ok(()),
            Err(error) if error.error.kind() == ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(error.error),
        }
    };
    fs::create_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let config = dir.join("config.toml");
    if !config.exists() {
        install(&config, DEFAULT_CONFIG)
            .map_err(|error| format!("{}: {error}", config.display()))?;
    }
    let color = dir.join("color.toml");
    if !color.exists() {
        install(&color, DEFAULT_COLOR).map_err(|error| format!("{}: {error}", color.display()))?;
    }
    Ok(())
}

struct SettingsFiles {
    config: Result<String, String>,
    color: Result<String, String>,
}

impl SettingsFiles {
    fn read(dir: &Path) -> Self {
        let read = |filename| {
            let path = dir.join(filename);
            fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))
        };
        Self {
            config: read("config.toml"),
            color: read("color.toml"),
        }
    }

    fn resolve(&self) -> SettingsUpdate {
        SettingsUpdate {
            commands: self
                .config
                .as_deref()
                .map_err(Clone::clone)
                .and_then(parse_commands),
            palette: self
                .color
                .as_deref()
                .map_err(Clone::clone)
                .and_then(parse_palette),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Context;

    #[test]
    fn a_single_keybind_table_is_shared_by_all_controls() {
        let settings = Settings::from_sources(
            "[keybinds]\nF2 = \"apply\"\nEscape = \"cancel\"",
            DEFAULT_COLOR,
        )
        .unwrap();
        for shortcuts in [
            &settings.keys.cmdline,
            &settings.keys.toolbar,
            &settings.keys.menu,
            &settings.keys.dialog,
        ] {
            assert!(Arc::ptr_eq(&settings.keys.editor, shortcuts));
            assert_eq!(
                shortcuts.command(Key::F2, Modifiers::NONE, false),
                Some(&Command::Edit(Action::Apply))
            );
            assert_eq!(shortcuts.command(Key::Enter, Modifiers::NONE, false), None);
        }

        let legacy =
            Settings::from_sources("[keybinds]\nF2 = \"apply\"\n[menu-keybinds]", DEFAULT_COLOR)
                .unwrap();
        assert_eq!(
            legacy.keys.menu.command(Key::F2, Modifiers::NONE, false),
            None
        );
        assert_eq!(
            legacy.keys.dialog.command(Key::F2, Modifiers::NONE, false),
            Some(&Command::Edit(Action::Apply))
        );
    }

    #[test]
    fn omitted_shortcuts_are_not_restored_and_contexts_can_use_different_keys() {
        let settings = Settings::from_sources(
            r#"
            [commands]
            executar = "cmdline-submit"
            recorte = "move-crop"
            [keybinds]
            F2 = "open-cmdline"
            "Alt+H" = { action = "recorte -3 0", repeat = true }
            [cmdline-keybinds]
            F2 = "executar"
        "#,
            DEFAULT_COLOR,
        )
        .unwrap();
        assert_eq!(
            settings
                .keys
                .editor
                .command(Key::Enter, Modifiers::CTRL, false),
            None
        );
        assert_eq!(
            settings
                .keys
                .editor
                .command(Key::Colon, Modifiers::SHIFT, false),
            None
        );
        assert_eq!(
            settings
                .keys
                .editor
                .command(Key::ArrowLeft, Modifiers::NONE, false),
            None
        );
        assert_eq!(
            settings
                .keys
                .cmdline
                .command(Key::Enter, Modifiers::NONE, false),
            None
        );
        assert_eq!(
            settings
                .keys
                .editor
                .command(Key::F2, Modifiers::NONE, false),
            Some(&Command::Edit(Action::OpenCmdline))
        );
        assert_eq!(
            settings
                .keys
                .cmdline
                .command(Key::F2, Modifiers::NONE, false),
            Some(&Command::Edit(Action::CmdlineSubmit))
        );
        assert_eq!(
            settings.keys.editor.command(Key::H, Modifiers::ALT, true),
            Some(&Command::AdjustCrop {
                dx: -3,
                dy: 0,
                resize: false
            })
        );
        assert!(
            Settings::from_sources("[keybinds]\nF2 = \"move-crop 100000 0\"", DEFAULT_COLOR)
                .is_err()
        );
    }

    #[test]
    fn default_shortcuts_keep_save_and_the_chooser_separate() {
        let shortcuts = Settings::default().keys.editor;
        let action = |key, mods| {
            shortcuts
                .command(key, mods, false)
                .and_then(Command::button_action)
        };
        assert_eq!(
            action(Key::Slash, Modifiers::CTRL),
            Some(Action::ToggleToolbar)
        );
        assert_eq!(action(Key::Slash, Modifiers::NONE), None);
        assert_eq!(
            action(Key::Space, Modifiers::NONE),
            Some(Action::TogglePlayback)
        );
        assert_eq!(action(Key::S, Modifiers::CTRL), Some(Action::Save));
        assert_eq!(
            action(Key::S, Modifiers::CTRL | Modifiers::SHIFT),
            Some(Action::SaveAs)
        );
    }

    #[test]
    fn two_chords_can_run_the_same_alias_with_independent_repeat() {
        let settings = Settings::from_sources(
            r#"
            [commands]
            sav = "save-as"
            [keybinds]
            "Ctrl + s" = "sav"
            "s" = { action = ":sav", repeat = true }
        "#,
            DEFAULT_COLOR,
        )
        .unwrap();
        let shortcuts = settings.keys.editor;
        assert_eq!(
            shortcuts.command(Key::S, Modifiers::CTRL, false),
            Some(&Command::Edit(Action::SaveAs))
        );
        assert_eq!(
            shortcuts.command(Key::S, Modifiers::NONE, true),
            Some(&Command::Edit(Action::SaveAs))
        );
        assert_eq!(shortcuts.command(Key::S, Modifiers::CTRL, true), None);
        assert_eq!(shortcuts.command(Key::R, Modifiers::NONE, false), None);
    }

    #[test]
    fn config_rejects_conflicting_chords_and_reports_bad_color() {
        let duplicate = r#"
            [keybinds]
            "Ctrl + S" = "write"
            "control+s" = "save-as"
        "#;
        assert!(
            Settings::from_sources(duplicate, DEFAULT_COLOR)
                .err()
                .unwrap()
                .contains("Duplicate shortcut")
        );
        assert!(
            Settings::from_sources("[commands]\nfoo = \"unknown\"", DEFAULT_COLOR)
                .err()
                .unwrap()
                .contains("Unknown action for command :foo")
        );
        let mut colors: toml::Table = toml::from_str(DEFAULT_COLOR).unwrap();
        colors.insert("accent".into(), "red".into());
        let invalid = toml::to_string(&colors).unwrap();
        assert!(
            Settings::from_sources("", &invalid)
                .err()
                .unwrap()
                .contains("color.toml: accent")
        );
    }

    #[test]
    fn installed_files_are_authoritative_and_existing_files_survive() {
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.toml");
        let color_path = dir.path().join("color.toml");
        install_defaults(dir.path()).unwrap();
        assert_eq!(fs::read_to_string(&config_path).unwrap(), DEFAULT_CONFIG);
        assert_eq!(fs::read_to_string(&color_path).unwrap(), DEFAULT_COLOR);

        let custom = "[commands]\ncrop-it = \"crop\"";
        let mut colors: toml::Table = toml::from_str(DEFAULT_COLOR).unwrap();
        colors.insert("canvas".into(), "#101218".into());
        let color = toml::to_string(&colors).unwrap();
        fs::write(&config_path, custom).unwrap();
        fs::write(&color_path, &color).unwrap();
        install_defaults(dir.path()).unwrap();
        assert_eq!(fs::read_to_string(config_path).unwrap(), custom);
        assert_eq!(fs::read_to_string(color_path).unwrap(), color);
        let mut settings = Settings::default();
        assert!(settings.reload(dir.path()).is_none());
        assert_eq!(settings.canvas(), Color32::from_rgb(16, 18, 24));
        assert_eq!(
            settings.keys.editor.command(Key::S, Modifiers::CTRL, false),
            None
        );
    }

    #[test]
    fn invalid_files_recover_independently_at_startup_and_during_reload() {
        let dir = tempfile::tempdir().unwrap();
        install_defaults(dir.path()).unwrap();
        let config = dir.path().join("config.toml");
        let color = dir.path().join("color.toml");
        let broken = "[broken";
        let mut palette: toml::Table = toml::from_str(DEFAULT_COLOR).unwrap();
        palette.insert("canvas".into(), "#123456".into());
        fs::write(&color, toml::to_string(&palette).unwrap()).unwrap();
        fs::write(&config, broken).unwrap();

        let mut settings = Settings::default();
        let error = settings.reload(dir.path()).unwrap();
        assert!(error.contains("config.toml"));
        assert_eq!(settings.canvas(), Color32::from_rgb(0x12, 0x34, 0x56));
        assert!(
            settings
                .keys
                .editor
                .command(Key::O, Modifiers::CTRL, false)
                .is_some()
        );

        fs::write(
            &config,
            "[commands]\nphoto = \"open\"\n[keybinds]\nF = \"photo\"",
        )
        .unwrap();
        fs::write(&color, broken).unwrap();
        assert!(
            settings
                .keys
                .editor
                .command(Key::F, Modifiers::NONE, false)
                .is_none()
        );
        let error = settings.reload(dir.path()).unwrap();
        assert!(error.contains("color.toml"));
        assert_eq!(settings.canvas(), Color32::from_rgb(0x12, 0x34, 0x56));
        assert!(
            settings
                .keys
                .editor
                .command(Key::F, Modifiers::NONE, false)
                .is_some()
        );

        let mut startup = Settings::default();
        let factory_canvas = startup.canvas();
        assert!(startup.reload(dir.path()).is_some());
        assert_eq!(startup.canvas(), factory_canvas);
        assert!(
            startup
                .keys
                .editor
                .command(Key::F, Modifiers::NONE, false)
                .is_some()
        );

        fs::write(&color, DEFAULT_COLOR).unwrap();
        assert_eq!(settings.canvas(), Color32::from_rgb(0x12, 0x34, 0x56));
        assert!(settings.reload(dir.path()).is_none());
        assert_eq!(settings.canvas(), factory_canvas);
    }

    #[test]
    fn only_color_toml_supplies_palette_values() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("colors.toml"), "surface = \"#242832\"").unwrap();
        fs::write(
            dir.path().join("config.toml"),
            "[colors]\naccent = \"#8DAAFF\"",
        )
        .unwrap();
        let mut settings = Settings::default();
        assert!(settings.reload(dir.path()).is_none());

        let color_path = dir.path().join("color.toml");
        assert_eq!(fs::read_to_string(&color_path).unwrap(), DEFAULT_COLOR);

        let mut color: toml::Table = toml::from_str(DEFAULT_COLOR).unwrap();
        color.insert("accent".into(), "#8DAAFF".into());
        fs::write(color_path, toml::to_string(&color).unwrap()).unwrap();
        assert!(settings.reload(dir.path()).is_none());

        let ctx = Context::default();
        settings.apply_theme(&ctx);
        assert_eq!(
            ctx.global_style().visuals.selection.bg_fill,
            Color32::from_rgb(141, 170, 255)
        );
        assert_eq!(
            ctx.global_style().visuals.window_fill,
            Color32::from_rgb(39, 44, 64)
        );
    }
}
