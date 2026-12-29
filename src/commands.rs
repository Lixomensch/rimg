use std::{borrow::Cow, collections::BTreeMap, path::PathBuf};

use crate::{
    document::{Adjustments, AspectRatio, Size},
    files::Format,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Open,
    ToggleToolbar,
    TogglePlayback,
    Crop,
    RotateClockwise,
    RotateCounterclockwise,
    FlipHorizontal,
    FlipVertical,
    Resize,
    Apply,
    Cancel,
    Undo,
    Redo,
    Fit,
    Actual,
    Save,
    SaveAs,
    Copy,
    Info,
    Adjust,
    ResetAdjustments,
    Pen,
    Text,
    ApplyText,
    TextNewline,
    OpenCmdline,
    CmdlineSubmit,
    CmdlineComplete,
    CmdlinePrevious,
    CmdlineNext,
    RedrawCrop,
    FocusToolbar,
    OpenToolbarMenu,
    MoveLeft,
    MoveRight,
    MoveUp,
    MoveDown,
    NavigatePrevious,
    NavigateNext,
    NavigateActivate,
}

impl Action {
    pub fn crop_direction(self) -> Option<(i32, i32)> {
        match self {
            Self::MoveLeft => Some((-1, 0)),
            Self::MoveRight => Some((1, 0)),
            Self::MoveUp => Some((0, -1)),
            Self::MoveDown => Some((0, 1)),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verb {
    Open,
    Write,
    WriteQuit,
    SaveAsQuit,
    Name,
    Format,
    Quality,
    Tone(ToneControl),
    Crop,
    MoveCrop,
    ResizeCrop,
    Resize,
    Exit,
    Quit,
    QuitDiscard,
    Edit(Action),
    Help,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToneControl {
    Brightness,
    Contrast,
}

impl ToneControl {
    pub fn value(self, tone: &mut Adjustments) -> &mut i8 {
        match self {
            Self::Brightness => &mut tone.brightness,
            Self::Contrast => &mut tone.contrast,
        }
    }
}

struct Spec {
    id: &'static str,
    description: &'static str,
    verb: Verb,
}

const ACTIONS: &[Spec] = &[
    Spec {
        id: "info",
        description: "Show image information",
        verb: Verb::Edit(Action::Info),
    },
    Spec {
        id: "adjust",
        description: "Adjust brightness and contrast",
        verb: Verb::Edit(Action::Adjust),
    },
    Spec {
        id: "reset-adjustments",
        description: "Reset the adjustment draft",
        verb: Verb::Edit(Action::ResetAdjustments),
    },
    Spec {
        id: "brightness",
        description: "Adjust brightness [-100..100]",
        verb: Verb::Tone(ToneControl::Brightness),
    },
    Spec {
        id: "contrast",
        description: "Adjust contrast [-100..100]",
        verb: Verb::Tone(ToneControl::Contrast),
    },
    Spec {
        id: "write",
        description: "Save beside the original [path]",
        verb: Verb::Write,
    },
    Spec {
        id: "save-as",
        description: "Choose where to save",
        verb: Verb::Edit(Action::SaveAs),
    },
    Spec {
        id: "save",
        description: "Save beside the original",
        verb: Verb::Edit(Action::Save),
    },
    Spec {
        id: "save-as-quit",
        description: "Choose where to save, then quit",
        verb: Verb::SaveAsQuit,
    },
    Spec {
        id: "name",
        description: "Set export filename [name]",
        verb: Verb::Name,
    },
    Spec {
        id: "format",
        description: "Set export format",
        verb: Verb::Format,
    },
    Spec {
        id: "quality",
        description: "Set export quality [1–100]",
        verb: Verb::Quality,
    },
    Spec {
        id: "copy",
        description: "Copy the edited image",
        verb: Verb::Edit(Action::Copy),
    },
    Spec {
        id: "quit",
        description: "Quit",
        verb: Verb::Quit,
    },
    Spec {
        id: "write-quit",
        description: "Save a copy and quit [path]",
        verb: Verb::WriteQuit,
    },
    Spec {
        id: "open",
        description: "Open image [path]",
        verb: Verb::Open,
    },
    Spec {
        id: "quit-discard",
        description: "Quit and discard edits",
        verb: Verb::QuitDiscard,
    },
    Spec {
        id: "exit",
        description: "Save edits if needed and quit",
        verb: Verb::Exit,
    },
    Spec {
        id: "undo",
        description: "Undo last edit",
        verb: Verb::Edit(Action::Undo),
    },
    Spec {
        id: "redo",
        description: "Redo last edit",
        verb: Verb::Edit(Action::Redo),
    },
    Spec {
        id: "pen",
        description: "Draw on the image",
        verb: Verb::Edit(Action::Pen),
    },
    Spec {
        id: "text",
        description: "Place a text box",
        verb: Verb::Edit(Action::Text),
    },
    Spec {
        id: "apply-text",
        description: "Apply the current text box",
        verb: Verb::Edit(Action::ApplyText),
    },
    Spec {
        id: "text-newline",
        description: "Insert a line break in the text box",
        verb: Verb::Edit(Action::TextNewline),
    },
    Spec {
        id: "focus-toolbar",
        description: "Focus the editing toolbar",
        verb: Verb::Edit(Action::FocusToolbar),
    },
    Spec {
        id: "open-toolbar-menu",
        description: "Enter the highlighted More menu",
        verb: Verb::Edit(Action::OpenToolbarMenu),
    },
    Spec {
        id: "cycle-controls",
        description: "Focus or complete the current control",
        verb: Verb::Edit(Action::FocusToolbar),
    },
    Spec {
        id: "move-left",
        description: "Move one step left",
        verb: Verb::Edit(Action::MoveLeft),
    },
    Spec {
        id: "move-right",
        description: "Move one step right",
        verb: Verb::Edit(Action::MoveRight),
    },
    Spec {
        id: "move-up",
        description: "Move one step up",
        verb: Verb::Edit(Action::MoveUp),
    },
    Spec {
        id: "move-down",
        description: "Move one step down",
        verb: Verb::Edit(Action::MoveDown),
    },
    Spec {
        id: "navigate-previous",
        description: "Highlight the previous control",
        verb: Verb::Edit(Action::NavigatePrevious),
    },
    Spec {
        id: "navigate-next",
        description: "Highlight the next control",
        verb: Verb::Edit(Action::NavigateNext),
    },
    Spec {
        id: "navigate-activate",
        description: "Activate the highlighted control",
        verb: Verb::Edit(Action::NavigateActivate),
    },
    Spec {
        id: "open-cmdline",
        description: "Open the command line",
        verb: Verb::Edit(Action::OpenCmdline),
    },
    Spec {
        id: "cmdline-submit",
        description: "Run the selected command",
        verb: Verb::Edit(Action::CmdlineSubmit),
    },
    Spec {
        id: "cmdline-complete",
        description: "Complete the selected command",
        verb: Verb::Edit(Action::CmdlineComplete),
    },
    Spec {
        id: "cmdline-previous",
        description: "Select the previous suggestion",
        verb: Verb::Edit(Action::CmdlinePrevious),
    },
    Spec {
        id: "cmdline-next",
        description: "Select the next suggestion",
        verb: Verb::Edit(Action::CmdlineNext),
    },
    Spec {
        id: "redraw-crop",
        description: "Draw a new crop selection",
        verb: Verb::Edit(Action::RedrawCrop),
    },
    Spec {
        id: "move-crop",
        description: "Move the crop selection [dx dy]",
        verb: Verb::MoveCrop,
    },
    Spec {
        id: "resize-crop",
        description: "Resize the crop selection [dx dy]",
        verb: Verb::ResizeCrop,
    },
    Spec {
        id: "crop",
        description: "Start cropping [16:9]",
        verb: Verb::Crop,
    },
    Spec {
        id: "rotate-clockwise",
        description: "Rotate right",
        verb: Verb::Edit(Action::RotateClockwise),
    },
    Spec {
        id: "rotate-counterclockwise",
        description: "Rotate left",
        verb: Verb::Edit(Action::RotateCounterclockwise),
    },
    Spec {
        id: "flip-horizontal",
        description: "Flip horizontally",
        verb: Verb::Edit(Action::FlipHorizontal),
    },
    Spec {
        id: "flip-vertical",
        description: "Flip vertically",
        verb: Verb::Edit(Action::FlipVertical),
    },
    Spec {
        id: "resize",
        description: "Resize [50%, 1920x, x1080, 1920x1080, 16:9]",
        verb: Verb::Resize,
    },
    Spec {
        id: "fit",
        description: "Fit to window",
        verb: Verb::Edit(Action::Fit),
    },
    Spec {
        id: "actual",
        description: "Show actual size",
        verb: Verb::Edit(Action::Actual),
    },
    Spec {
        id: "apply",
        description: "Apply current edit",
        verb: Verb::Edit(Action::Apply),
    },
    Spec {
        id: "cancel",
        description: "Cancel current edit",
        verb: Verb::Edit(Action::Cancel),
    },
    Spec {
        id: "toggle-playback",
        description: "Play or pause GIF",
        verb: Verb::Edit(Action::TogglePlayback),
    },
    Spec {
        id: "toggle-toolbar",
        description: "Toggle editing toolbar",
        verb: Verb::Edit(Action::ToggleToolbar),
    },
    Spec {
        id: "help",
        description: "Show all commands",
        verb: Verb::Help,
    },
];

pub(crate) struct Entry {
    pub(crate) name: String,
    spec: &'static Spec,
}

impl Entry {
    pub(crate) fn description(&self) -> &'static str {
        self.spec.description
    }
}

pub struct Commands(Vec<Entry>);

impl Commands {
    pub fn from_aliases(aliases: BTreeMap<String, String>) -> Result<Self, String> {
        let mut entries = Vec::new();
        for (name, action) in aliases {
            if name.is_empty()
                || !name
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '!'))
            {
                return Err(format!("Invalid command name: {name:?}"));
            }
            let rank = ACTIONS
                .iter()
                .position(|spec| spec.id == action)
                .ok_or_else(|| format!("Unknown action for command :{name}: {action}"))?;
            entries.push((
                rank,
                Entry {
                    name,
                    spec: &ACTIONS[rank],
                },
            ));
        }
        entries.sort_by_key(|(rank, _)| *rank);
        Ok(Self(entries.into_iter().map(|(_, entry)| entry).collect()))
    }

    pub fn for_binding(&self, input: &str) -> Result<Command, String> {
        parse_with(self, input.trim().trim_start_matches(':'), true)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ResizeInput {
    Percent(f64),
    Width(u32),
    Height(u32),
    Exact(Size),
}

impl ResizeInput {
    fn parse(input: &str) -> Result<Self, String> {
        let error = || "Enter a resize value such as 50%, 1920x, x1080 or 1920x1080.".to_owned();
        if let Some(percent) = input.strip_suffix('%') {
            let percent: f64 = percent.parse().map_err(|_| error())?;
            if percent.is_finite() && percent > 0.0 {
                return Ok(Self::Percent(percent));
            }
            return Err(error());
        }

        let (width, height) = input.split_once(['x', 'X', '×']).ok_or_else(error)?;
        let dimension = |text: &str| {
            text.parse::<u32>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or_else(error)
        };
        match (width, height) {
            ("", height) => Ok(Self::Height(dimension(height)?)),
            (width, "") => Ok(Self::Width(dimension(width)?)),
            (width, height) => Ok(Self::Exact(Size::checked(
                dimension(width)?,
                dimension(height)?,
            )?)),
        }
    }

    pub fn resolve(self, size: Size) -> Result<Size, String> {
        let width = f64::from(size.width);
        let height = f64::from(size.height);
        let scale = |pixels: f64, factor: f64| (pixels * factor).round().max(1.0) as u32;
        match self {
            Self::Percent(percent) => Size::checked(
                scale(width, percent / 100.0),
                scale(height, percent / 100.0),
            ),
            Self::Width(target) => Size::checked(target, scale(height, f64::from(target) / width)),
            Self::Height(target) => Size::checked(scale(width, f64::from(target) / height), target),
            Self::Exact(target) => Ok(target),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Open(Option<PathBuf>),
    Write { path: Option<PathBuf>, quit: bool },
    SaveAsQuit,
    Name(Option<String>),
    Format(Option<Format>),
    Quality(Option<u8>),
    Tone(ToneControl, Option<i8>),
    Crop(AspectRatio),
    AdjustCrop { dx: i32, dy: i32, resize: bool },
    Resize(ResizeInput),
    ResizeRatio(AspectRatio),
    Exit,
    Quit { discard: bool },
    Edit(Action),
    Help,
}

impl Command {
    pub fn button_action(&self) -> Option<Action> {
        match self {
            Self::Open(None) => Some(Action::Open),
            Self::Write {
                path: None,
                quit: false,
            } => Some(Action::Save),
            Self::Edit(action) => Some(*action),
            _ => None,
        }
    }
}

pub(crate) fn parse(commands: &Commands, input: &str) -> Result<Command, String> {
    parse_with(commands, input, false)
}

fn parse_with(commands: &Commands, input: &str, action_ids: bool) -> Result<Command, String> {
    let input = input.trim();
    let (name, argument) = input.split_once(char::is_whitespace).unwrap_or((input, ""));
    let argument = argument.trim();
    let spec = commands
        .0
        .iter()
        .find(|entry| entry.name == name)
        .map(|entry| entry.spec)
        .or_else(|| {
            if action_ids {
                ACTIONS.iter().find(|spec| spec.id == name)
            } else {
                None
            }
        })
        .ok_or_else(|| format!("Unknown command: {name}"))?;
    let takes_argument = matches!(
        spec.verb,
        Verb::Open
            | Verb::Write
            | Verb::WriteQuit
            | Verb::Name
            | Verb::Format
            | Verb::Quality
            | Verb::Tone(_)
            | Verb::Crop
            | Verb::MoveCrop
            | Verb::ResizeCrop
            | Verb::Resize
    );
    if !takes_argument && !argument.is_empty() {
        return Err(format!(":{name} takes no arguments"));
    }
    let value = if argument.is_empty() {
        None
    } else if argument.starts_with(['\'', '"']) {
        let quote = argument.chars().next().expect("starts with quote");
        Some(
            argument[1..]
                .strip_suffix(quote)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| "Enter a value with matching quotes".to_owned())?,
        )
    } else {
        Some(argument)
    };
    let path = || -> Result<Option<PathBuf>, String> {
        let Some(unquoted) = value else {
            return Ok(None);
        };
        let path = if let Some(relative) = unquoted.strip_prefix("~/") {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .ok_or_else(|| "HOME is unavailable for this path".to_owned())?
                .join(relative)
        } else {
            PathBuf::from(unquoted)
        };
        Ok(Some(path))
    };
    Ok(match spec.verb {
        Verb::Open => Command::Open(path()?),
        Verb::Write | Verb::WriteQuit => Command::Write {
            path: path()?,
            quit: spec.verb == Verb::WriteQuit,
        },
        Verb::SaveAsQuit => Command::SaveAsQuit,
        Verb::Name => Command::Name(value.map(str::to_owned)),
        Verb::Format => Command::Format(
            value
                .map(|value| {
                    Format::from_name(value).ok_or_else(|| {
                        #[cfg(not(feature = "heif"))]
                        if value.eq_ignore_ascii_case("avif") {
                            return "Build with --features heif for AVIF export.".to_owned();
                        }
                        "Choose a supported export format.".to_owned()
                    })
                })
                .transpose()?,
        ),
        Verb::Quality => Command::Quality(
            value
                .map(|value| {
                    value
                        .parse::<u8>()
                        .ok()
                        .filter(|n| (1..=100).contains(n))
                        .ok_or_else(|| "Enter an export quality from 1 to 100.".to_owned())
                })
                .transpose()?,
        ),
        Verb::Tone(control) => Command::Tone(
            control,
            value
                .map(|value| {
                    value
                        .parse::<i8>()
                        .ok()
                        .filter(|n| (-Adjustments::LIMIT..=Adjustments::LIMIT).contains(n))
                        .ok_or_else(|| "Enter a whole number from -100 to 100.".to_owned())
                })
                .transpose()?,
        ),
        Verb::Crop => match value {
            None | Some("free") => Command::Edit(Action::Crop),
            Some(value) => Command::Crop(AspectRatio::parse(value)?),
        },
        Verb::MoveCrop | Verb::ResizeCrop => {
            let mut words = value.unwrap_or_default().split_whitespace();
            let delta = |word: Option<&str>| {
                word.and_then(|word| word.parse::<i32>().ok())
                    .filter(|n| n.unsigned_abs() <= crate::document::MAX_DIMENSION)
                    .ok_or_else(|| "Enter two pixel offsets, for example -1 0.".to_owned())
            };
            let dx = delta(words.next())?;
            let dy = delta(words.next())?;
            if words.next().is_some() {
                return Err("Enter exactly two pixel offsets.".into());
            }
            Command::AdjustCrop {
                dx,
                dy,
                resize: spec.verb == Verb::ResizeCrop,
            }
        }
        Verb::Resize => match value {
            Some(value) if value.contains(':') => Command::ResizeRatio(AspectRatio::parse(value)?),
            Some(value) => Command::Resize(ResizeInput::parse(value)?),
            None => Command::Edit(Action::Resize),
        },
        Verb::Exit => Command::Exit,
        Verb::Quit | Verb::QuitDiscard => Command::Quit {
            discard: spec.verb == Verb::QuitDiscard,
        },
        Verb::Edit(action) => Command::Edit(action),
        Verb::Help => Command::Help,
    })
}

pub(crate) fn suggestions<'a>(
    commands: &'a Commands,
    input: &'a str,
) -> impl Iterator<Item = &'a Entry> {
    let prefix = input.trim_start();
    commands.0.iter().filter(move |entry| {
        !prefix.contains(char::is_whitespace) && entry.name.starts_with(prefix)
    })
}

pub(crate) struct Completion<'a> {
    pub label: &'a str,
    pub input: Cow<'a, str>,
    pub description: &'static str,
    pub argument: bool,
    pub has_arguments: bool,
}

fn argument_choices(verb: Verb) -> impl Iterator<Item = (&'static str, &'static str)> {
    let ratios: &[(&str, AspectRatio)] = match verb {
        Verb::Crop | Verb::Resize => &AspectRatio::PRESETS,
        _ => &[],
    };
    let description = if verb == Verb::Crop {
        "Crop aspect ratio"
    } else {
        "Set resize aspect ratio"
    };
    let values: &[(&str, &str)] = match verb {
        Verb::Tone(_) => &[
            ("-25", "Decrease by 25 from neutral"),
            ("-10", "Decrease by 10 from neutral"),
            ("0", "Neutral"),
            ("10", "Increase by 10 from neutral"),
            ("25", "Increase by 25 from neutral"),
        ],
        Verb::Crop => &[("free", "Free crop")],
        Verb::Resize => &[
            ("25%", "Quarter size"),
            ("50%", "Half size"),
            ("75%", "Three-quarter size"),
            ("150%", "One and a half times the size"),
            ("200%", "Double size"),
            ("1920x", "Width 1920 px, keep ratio"),
            ("x1080", "Height 1080 px, keep ratio"),
            ("1920x1080", "Exact dimensions"),
        ],
        Verb::Format => &[
            ("png", "Lossless PNG"),
            ("jpeg", "JPEG"),
            ("webp", "Lossless WebP"),
            #[cfg(feature = "heif")]
            ("avif", "AVIF"),
        ],
        Verb::Quality => &[
            ("75", "Export quality"),
            ("85", "Export quality"),
            ("90", "Export quality"),
            ("95", "Export quality"),
            ("100", "Export quality"),
        ],
        _ => &[],
    };
    ratios
        .iter()
        .map(move |(label, _)| (*label, description))
        .chain(values.iter().copied())
}

pub(crate) fn completions<'a>(commands: &'a Commands, input: &'a str) -> Vec<Completion<'a>> {
    let Some((name, argument)) = input.trim_start().split_once(char::is_whitespace) else {
        return suggestions(commands, input)
            .map(|entry| Completion {
                label: &entry.name,
                input: Cow::Borrowed(&entry.name),
                description: entry.description(),
                argument: false,
                has_arguments: argument_choices(entry.spec.verb).next().is_some(),
            })
            .collect();
    };
    let Some(entry) = commands.0.iter().find(|entry| entry.name == name) else {
        return Vec::new();
    };
    let prefix = argument.trim_start().to_ascii_lowercase();
    argument_choices(entry.spec.verb)
        .filter(|(value, _)| value.starts_with(&prefix))
        .map(|(value, description)| Completion {
            label: value,
            input: Cow::Owned(format!("{} {value}", entry.name)),
            description,
            argument: true,
            has_arguments: false,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tone_commands_validate_and_complete_configured_aliases() {
        let commands = Commands::from_aliases(BTreeMap::from([
            ("light".into(), "brightness".into()),
            ("contrast".into(), "contrast".into()),
        ]))
        .unwrap();
        assert!(matches!(
            parse(&commands, "light"),
            Ok(Command::Tone(ToneControl::Brightness, None))
        ));
        assert!(matches!(
            parse(&commands, "light -100"),
            Ok(Command::Tone(ToneControl::Brightness, Some(-100)))
        ));
        assert!(matches!(
            parse(&commands, "contrast +100"),
            Ok(Command::Tone(ToneControl::Contrast, Some(100)))
        ));
        for input in [
            "light -101",
            "contrast 101",
            "contrast 2.5",
            "brightness 10",
        ] {
            assert!(parse(&commands, input).is_err(), "{input}");
        }
        let choices: Vec<_> = completions(&commands, "light -")
            .into_iter()
            .map(|entry| entry.input.into_owned())
            .collect();
        assert_eq!(choices, ["light -25", "light -10"]);
    }
    use crate::settings::{Settings, install_defaults};
    use egui::{Key, Modifiers};

    #[test]
    fn argument_completion_uses_configured_aliases_and_only_suggests_known_values() {
        let commands = Commands::from_aliases(BTreeMap::from([
            ("cortar".to_owned(), "crop".to_owned()),
            ("f".to_owned(), "format".to_owned()),
            ("e".to_owned(), "open".to_owned()),
            ("n".to_owned(), "name".to_owned()),
            ("r".to_owned(), "resize".to_owned()),
        ]))
        .unwrap();
        let inputs = |text: &str| {
            completions(&commands, text)
                .into_iter()
                .map(|entry| entry.input.into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(inputs("cortar 1:").as_slice(), ["cortar 1:1"]);
        assert_eq!(
            inputs("cortar "),
            ["cortar 1:1", "cortar 4:3", "cortar 16:9", "cortar free"]
        );
        assert_eq!(inputs("f W"), ["f webp"]);
        assert_eq!(inputs("r 50"), ["r 50%"]);
        assert!(inputs("e ").is_empty());
        assert!(inputs("n sample").is_empty());
        assert_eq!(
            parse(&commands, "cortar free"),
            Ok(Command::Edit(Action::Crop))
        );
        assert_eq!(
            parse(&commands, "r 4:3"),
            Ok(Command::ResizeRatio(AspectRatio::parse("4:3").unwrap()))
        );
    }

    #[test]
    fn imported_command_names_are_used_for_execution_and_completion() {
        let dir = tempfile::tempdir().unwrap();
        install_defaults(dir.path()).unwrap();
        std::fs::write(
            dir.path().join("config.toml"),
            "[commands]\ncrop-it = \"crop\"\nw = \"write-quit\"\n",
        )
        .unwrap();
        let mut settings = crate::settings::Settings::default();
        assert!(settings.reload(dir.path()).is_none());
        let commands = settings.commands;
        assert_eq!(parse(&commands, "crop-it"), Ok(Command::Edit(Action::Crop)));
        assert_eq!(
            parse(&commands, "w"),
            Ok(Command::Write {
                path: None,
                quit: true
            })
        );
        assert_eq!(
            suggestions(&commands, "crop-")
                .next()
                .map(|entry| entry.name.as_str()),
            Some("crop-it")
        );
        assert!(parse(&commands, "crop").is_err());
    }

    #[test]
    fn parses_write_quit_and_paths_with_spaces() {
        let commands = Settings::default().commands;
        let parse = |input| parse(&commands, input);
        assert_eq!(
            parse("wq \"test files/Output.PNG\""),
            Ok(Command::Write {
                path: Some(PathBuf::from("test files/Output.PNG")),
                quit: true,
            })
        );
        assert_eq!(
            parse("e test files/source.png"),
            Ok(Command::Open(Some("test files/source.png".into())))
        );
        assert_eq!(parse("q!"), Ok(Command::Quit { discard: true }));
        assert!(parse("q! extra").is_err());
        assert!(parse("e \"missing").is_err());
    }

    #[test]
    fn export_commands_keep_destination_and_preferences_separate() {
        let commands = Settings::default().commands;
        assert_eq!(
            parse(&commands, "w"),
            Ok(Command::Write {
                path: None,
                quit: false
            })
        );
        assert_eq!(parse(&commands, "sav"), Ok(Command::Edit(Action::SaveAs)));
        assert_eq!(parse(&commands, "savq"), Ok(Command::SaveAsQuit));
        assert!(parse(&commands, "saveas").is_err());
        assert_eq!(
            suggestions(&commands, "sa")
                .next()
                .map(|entry| entry.name.as_str()),
            Some("sav")
        );
        assert_eq!(
            parse(&commands, "name \"final photo\""),
            Ok(Command::Name(Some("final photo".into())))
        );
        assert_eq!(
            parse(&commands, "format WebP"),
            Ok(Command::Format(Some(Format::WebP)))
        );
        assert_eq!(parse(&commands, "name"), Ok(Command::Name(None)));
        assert!(parse(&commands, "format gif").is_err());
    }

    #[test]
    fn parses_copy_quality_crop_and_resize_arguments() {
        let settings = Settings::default();
        let commands = &settings.commands;
        assert_eq!(parse(commands, "copy"), Ok(Command::Edit(Action::Copy)));
        assert_eq!(
            settings.keys.editor.command(Key::Y, Modifiers::NONE, false),
            Some(&Command::Edit(Action::Copy))
        );
        assert_eq!(parse(commands, "quality"), Ok(Command::Quality(None)));
        assert_eq!(
            parse(commands, "quality 85"),
            Ok(Command::Quality(Some(85)))
        );
        assert_eq!(
            parse(commands, "crop 1920:1080"),
            Ok(Command::Crop(AspectRatio::parse("16:9").unwrap()))
        );
        assert_eq!(parse(commands, "resize"), Ok(Command::Edit(Action::Resize)));
        let size = Size::checked(3840, 2160).unwrap();
        for (input, width, height) in [
            ("resize 50%", 1920, 1080),
            ("resize 12.5%", 480, 270),
            ("resize 1920x", 1920, 1080),
            ("resize x540", 960, 540),
            ("resize 800x600", 800, 600),
        ] {
            let Ok(Command::Resize(resize)) = parse(commands, input) else {
                panic!("{input}")
            };
            assert_eq!(resize.resolve(size), Size::checked(width, height));
        }

        for input in [
            "copy extra",
            "quality 0",
            "quality 101",
            "crop 16:0",
            "resize 0%",
            "resize NaN%",
            "resize 0x",
        ] {
            assert!(parse(commands, input).is_err(), "{input}");
        }
        assert!(ResizeInput::Width(40_000).resolve(size).is_err());
    }

    #[test]
    fn annotation_commands_and_shortcuts_use_the_configured_actions() {
        let settings = Settings::default();
        for (name, key, modifiers, action) in [
            ("pen", Key::P, Modifiers::NONE, Action::Pen),
            ("text", Key::T, Modifiers::NONE, Action::Text),
            ("apply", Key::Enter, Modifiers::NONE, Action::Apply),
            (
                "text-newline",
                Key::Enter,
                Modifiers::SHIFT,
                Action::TextNewline,
            ),
        ] {
            assert_eq!(parse(&settings.commands, name), Ok(Command::Edit(action)));
            assert_eq!(
                settings.keys.editor.command(key, modifiers, false),
                Some(&Command::Edit(action))
            );
        }
    }

    #[test]
    fn completes_names_and_aliases_without_completing_paths() {
        let commands = Settings::default().commands;
        assert_eq!(
            suggestions(&commands, "wr")
                .next()
                .map(|entry| entry.name.as_str()),
            Some("write")
        );
        assert_eq!(
            suggestions(&commands, "rotate-")
                .next()
                .map(|entry| entry.name.as_str()),
            Some("rotate-left")
        );
        assert!(suggestions(&commands, "e Two").next().is_none());
        assert_eq!(parse(&commands, "undo"), Ok(Command::Edit(Action::Undo)));
    }
}
