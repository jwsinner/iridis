//! The user keymap (B-07, ADR 0454): `keymap.txt` in the app-data directory, read once at
//! startup and applied after every default binding, so a line in it wins over the default
//! for the same keys.
//!
//! ```text
//! iridis-keymap 1
//! # keys        action            [context]
//! secondary-e   QuickOpen
//! ctrl-k ctrl-t ToggleTheme
//! secondary-p   none              Workspace
//! ```
//!
//! Keys use GPUI's notation (`ctrl-`, `alt-`, `shift-`, `cmd-`, and `secondary-`, which is
//! Cmd on macOS and Ctrl elsewhere); chords are separated by a space. The action is an
//! Iridis action by its name (`QuickOpen`) or any action by its full name
//! (`picker::Confirm`); `none` unbinds the keys. The context defaults to `Workspace`.
//! A line that does not parse is skipped and reported in the log; the rest still apply.
//!
//! Vim mode's mappings (V-01, ADR 0678) live in the same file in Vim's notation: lines that
//! start with a map command or `let mapleader` (`nmap <leader>ff GoToFile`, `imap jk
//! <Esc>`, `nnoremap <C-h> <C-w>h`). This parser leaves them to [`vim_lines`].
//!
//! The file applies at startup only: GPUI cannot remove one binding, and clearing them
//! would drop gpui-kit's own (text input, menus). Saving it says so in the status bar.

use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::*;

pub const FILE: &str = "keymap.txt";
const HEADER: &str = "iridis-keymap 1";

/// One parsed line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub keys: String,
    /// The full action name (`iridis::QuickOpen`), or `None` to unbind the keys.
    pub action: Option<String>,
    pub context: String,
}

/// Parses the file. Lines that do not parse come back as `(line number, reason)`.
pub fn parse(text: &str) -> (Vec<Entry>, Vec<(usize, String)>) {
    let mut lines = text.lines().enumerate();
    let mut errors = Vec::new();
    match lines.next() {
        Some((_, h)) if h.trim() == HEADER => {}
        _ => {
            return (
                Vec::new(),
                vec![(1, format!("the first line must be `{HEADER}`"))],
            );
        }
    }
    let mut out = Vec::new();
    for (i, line) in lines {
        if crate::vim::mapping::is_vim_line(line.trim()) {
            continue;
        }
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        // The action is the first word that is `none`, has a namespace, or is capitalised
        // (GPUI keys are lower case); the words before it are the keys.
        let Some(at) = words
            .iter()
            .position(|w| w == &"none" || w.contains("::") || w.starts_with(char::is_uppercase))
        else {
            errors.push((i + 1, "no action name".to_owned()));
            continue;
        };
        if at == 0 {
            errors.push((i + 1, "no keys before the action".to_owned()));
            continue;
        }
        let context = match &words[at + 1..] {
            [] => crate::actions::WORKSPACE.to_owned(),
            rest => rest.join(" "),
        };
        let name = words[at];
        out.push(Entry {
            keys: words[..at].join(" "),
            action: match name {
                "none" => None,
                n if n.contains("::") => Some(n.to_owned()),
                n => Some(format!("iridis::{n}")),
            },
            context,
        });
    }
    (out, errors)
}

/// The file's Vim lines (map commands and `let mapleader`), in order. They are taken whole:
/// `#` is a key in Vim notation, so only lines that start with it are comments.
pub fn vim_lines(text: &str) -> Vec<String> {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some(HEADER) {
        return Vec::new();
    }
    lines
        .map(str::trim)
        .filter(|l| crate::vim::mapping::is_vim_line(l))
        .map(str::to_owned)
        .collect()
}

/// Actions the user keymap binds or unbinds keys of (their palette labels are read from
/// the live keymap, not the built-in table).
#[derive(Default)]
struct UserKeymap {
    touched: HashSet<String>,
    /// Some line unbinds keys: any label may have changed.
    unbinds: bool,
}

impl Global for UserKeymap {}

/// Reads `keymap.txt` (a missing file is the common case: one failed open) and binds it.
pub fn apply(cx: &mut App) {
    let Some(text) =
        crate::paths::data_dir().and_then(|d| std::fs::read_to_string(d.join(FILE)).ok())
    else {
        return;
    };
    cx.set_global(crate::editor::VimKeymap(vim_lines(&text)));
    let (entries, errors) = parse(&text);
    cx.set_global(crate::editor::UserCtrlKeys(crate::editor::user_ctrl_keys(
        &entries,
    )));
    for (line, why) in errors {
        log::warn!("{FILE}:{line}: {why}");
    }
    let mut state = UserKeymap::default();
    let mut bindings = Vec::new();
    for e in entries {
        let action: Box<dyn Action> = match &e.action {
            None => Box::new(NoAction),
            Some(name) => match cx.build_action(name, None) {
                Ok(a) => a,
                Err(err) => {
                    log::warn!("{FILE}: {name}: {err}");
                    continue;
                }
            },
        };
        let predicate = match KeyBindingContextPredicate::parse(&e.context) {
            Ok(p) => Some(Rc::new(p)),
            Err(err) => {
                log::warn!("{FILE}: context `{}`: {err}", e.context);
                continue;
            }
        };
        match KeyBinding::load(&e.keys, action, predicate, false, None, cx) {
            Ok(b) => {
                match &e.action {
                    Some(name) => {
                        state.touched.insert(name.clone());
                    }
                    None => state.unbinds = true,
                }
                bindings.push(b);
            }
            Err(err) => log::warn!("{FILE}: keys `{}`: {err}", e.keys),
        }
    }
    cx.bind_keys(bindings);
    cx.set_global(state);
}

/// The shortcut the palette shows for `action`: `default` (the built-in label) unless the
/// user keymap changed this action's keys, then the live keymap's highest-precedence one.
pub fn label(action: &dyn Action, default: &'static str, cx: &App) -> SharedString {
    let rebound = cx
        .try_global::<UserKeymap>()
        .is_some_and(|k| k.unbinds || k.touched.contains(action.name()));
    if !rebound {
        return crate::actions::shortcut_label(default);
    }
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    match keymap.bindings_for_action(action).last() {
        Some(b) => SharedString::from(format_keys(b.keystrokes(), cfg!(target_os = "macos"))),
        None => SharedString::new_static(""),
    }
}

/// A binding's keys as a label: Apple's glyphs (`⇧⌘P`) on macOS, `Ctrl+Shift+P` elsewhere.
pub fn format_keys(keys: &[KeybindingKeystroke], mac: bool) -> String {
    keys.iter()
        .map(|k| format_chord(k.modifiers(), k.key(), mac))
        .collect::<Vec<_>>()
        .join(" ")
}

fn format_chord(m: &Modifiers, key: &str, mac: bool) -> String {
    let mut out = String::new();
    if mac {
        for (on, glyph) in [
            (m.control, '⌃'),
            (m.alt, '⌥'),
            (m.shift, '⇧'),
            (m.platform, '⌘'),
        ] {
            if on {
                out.push(glyph);
            }
        }
    } else {
        for (on, name) in [
            (m.control, "Ctrl+"),
            (m.alt, "Alt+"),
            (m.shift, "Shift+"),
            (m.platform, if cfg!(windows) { "Win+" } else { "Super+" }),
        ] {
            if on {
                out.push_str(name);
            }
        }
    }
    out.push_str(&key_name(key, mac));
    out
}

fn key_name(key: &str, mac: bool) -> String {
    let named = match (key, mac) {
        ("left", true) => "←",
        ("right", true) => "→",
        ("up", true) => "↑",
        ("down", true) => "↓",
        ("backspace", true) => "⌫",
        ("delete", true) => "⌦",
        ("enter", true) => "↩",
        ("escape", true) => "⎋",
        ("left", false) => "Left",
        ("right", false) => "Right",
        ("up", false) => "Up",
        ("down", false) => "Down",
        ("backspace", false) => "Backspace",
        ("delete", false) => "Del",
        ("enter", false) => "Enter",
        ("escape", false) => "Esc",
        ("space", _) => "Space",
        ("tab", _) => "Tab",
        ("pageup", _) => "PgUp",
        ("pagedown", _) => "PgDn",
        ("home", _) => "Home",
        ("end", _) => "End",
        _ => "",
    };
    if !named.is_empty() {
        return named.to_owned();
    }
    key.to_uppercase()
}

/// The text a new keymap file starts with: the format, and every action a line can name.
pub fn template() -> String {
    let mut out = format!(
        "{HEADER}\n\
         # Your key bindings, applied over the defaults at the next launch (ADR 0454).\n\
         # <keys> <action> [context]   e.g.  secondary-e QuickOpen\n\
         # Keys: ctrl- alt- shift- cmd- secondary- (Cmd on macOS, Ctrl elsewhere); a space\n\
         # separates the chords of a sequence. `none` unbinds the keys. The context is\n\
         # Workspace unless given (Editor: `Input && mode == editor`; Files: FileTree).\n\
         #\n\
         # Vim mode (editor.vim on) reads mappings in Vim's notation from this file too:\n\
         #   let mapleader = \" \"            (Space is the default leader)\n\
         #   nmap <leader>ff QuickOpen        (an action by name)\n\
         #   imap jk <Esc>                    (keys; nnoremap/inoremap/vnoremap: not remapped)\n\
         #   nnoremap <C-h> <C-w>h\n\
         # Map commands: map nmap vmap xmap omap imap cmap, their noremap forms, and unmap.\n\
         #\n\
         # Actions:\n"
    );
    let mut names: Vec<&str> = gpui_kit::generate_list_of_all_registered_actions()
        .map(|a| a.name)
        .filter(|n| n.starts_with("iridis::"))
        .map(|n| n.trim_start_matches("iridis::"))
        .collect();
    names.sort_unstable();
    for n in names {
        out.push_str("#   ");
        out.push_str(n);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{Entry, format_keys, parse, template, vim_lines};
    use gpui_kit::{KeybindingKeystroke, Keystroke};

    #[test]
    fn vim_lines_are_kept_apart() {
        let text = "iridis-keymap 1\n\
                    secondary-e QuickOpen\n\
                    let mapleader = \",\"\n\
                    nmap <leader># QuickOpen\n\
                    inoremap jk <Esc>\n\
                    # nmap commented out\n";
        let (e, errors) = parse(text);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(e.len(), 1);
        assert_eq!(
            vim_lines(text),
            vec![
                "let mapleader = \",\"",
                "nmap <leader># QuickOpen",
                "inoremap jk <Esc>"
            ]
        );
        assert!(vim_lines("no header\nnmap x y").is_empty());
    }

    #[test]
    fn parses_bindings_unbinds_and_contexts() {
        let (e, errors) = parse(
            "iridis-keymap 1\n\
             # a comment\n\
             secondary-e QuickOpen\n\
             ctrl-k ctrl-t   ToggleTheme   # trailing comment\n\
             secondary-p none\n\
             enter picker::Confirm Picker\n\
             f5 RunAllTests Input && mode == editor\n\
             justkeys\n\
             Quit\n",
        );
        assert_eq!(
            e,
            vec![
                Entry {
                    keys: "secondary-e".into(),
                    action: Some("iridis::QuickOpen".into()),
                    context: "Workspace".into()
                },
                Entry {
                    keys: "ctrl-k ctrl-t".into(),
                    action: Some("iridis::ToggleTheme".into()),
                    context: "Workspace".into()
                },
                Entry {
                    keys: "secondary-p".into(),
                    action: None,
                    context: "Workspace".into()
                },
                Entry {
                    keys: "enter".into(),
                    action: Some("picker::Confirm".into()),
                    context: "Picker".into()
                },
                Entry {
                    keys: "f5".into(),
                    action: Some("iridis::RunAllTests".into()),
                    context: "Input && mode == editor".into()
                },
            ]
        );
        assert_eq!(
            errors,
            vec![
                (8, "no action name".to_owned()),
                (9, "no keys before the action".to_owned())
            ]
        );
    }

    #[test]
    fn a_wrong_header_applies_nothing() {
        let (e, errors) = parse("secondary-e QuickOpen\n");
        assert!(e.is_empty());
        assert_eq!(errors.len(), 1);
        assert!(parse("").0.is_empty());
    }

    #[test]
    fn labels_follow_the_os() {
        let k = |s| {
            Keystroke::parse(s)
                .map(KeybindingKeystroke::from_keystroke)
                .unwrap()
        };
        let p = [k("ctrl-shift-p")];
        assert_eq!(format_keys(&p, false), "Ctrl+Shift+P");
        let p = [k("cmd-shift-p")];
        assert_eq!(format_keys(&p, true), "⇧⌘P");
        let chord = [k("ctrl-k"), k("ctrl-i")];
        assert_eq!(format_keys(&chord, false), "Ctrl+K Ctrl+I");
        assert_eq!(format_keys(&[k("shift-alt-f5")], false), "Alt+Shift+F5");
        assert_eq!(format_keys(&[k("ctrl-`")], false), "Ctrl+`");
        assert_eq!(format_keys(&[k("alt-left")], true), "⌥←");
    }

    /// DBG-10 (ADR 0555): the IntelliJ debugger keys the READMEs print parse and name
    /// real actions.
    #[test]
    fn the_intellij_debugger_keymaps_parse() {
        let known: Vec<&str> = gpui_kit::generate_list_of_all_registered_actions()
            .map(|a| a.name)
            .collect();
        for text in [
            crate::actions::debug_keys::INTELLIJ_KEYMAP,
            crate::actions::debug_keys::INTELLIJ_KEYMAP_MAC,
        ] {
            let (e, errors) = parse(text);
            assert!(errors.is_empty(), "{errors:?}");
            assert_eq!(e.len(), 8);
            for x in &e {
                let a = x.action.as_deref().unwrap();
                assert!(known.contains(&a), "{a} is not an action");
            }
        }
    }

    #[test]
    fn the_template_lists_the_actions_and_parses_clean() {
        let t = template();
        assert!(t.contains("#   QuickOpen\n"), "{t}");
        let (e, errors) = parse(&t);
        assert!(e.is_empty() && errors.is_empty(), "{errors:?}");
    }
}
