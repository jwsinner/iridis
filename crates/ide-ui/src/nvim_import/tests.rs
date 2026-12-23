//! The V-02 fixtures through the app's own target: the same goldens as ide-nvim's replica
//! (`crates/ide-nvim/tests/fixtures.rs`), so the replica cannot drift from the app.

use std::path::{Path, PathBuf};

use ide_nvim::translate::{Mode, Target};
use ide_nvim::{Dump, report, statics, translate};

use super::AppTarget;

fn data() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../ide-nvim/tests/data")
}

fn actions() -> Vec<&'static str> {
    gpui_kit::generate_list_of_all_registered_actions()
        .map(|a| a.name)
        .collect()
}

fn target() -> AppTarget {
    AppTarget::new(&actions(), None, false)
}

fn same(name: &str, prefix: &str, r: &ide_nvim::Report) {
    let dir = data().join(name);
    for (file, got) in [
        (format!("{prefix}report.golden"), report::text(r)),
        (format!("{prefix}keymap.golden"), report::block(r)),
    ] {
        let want = std::fs::read_to_string(dir.join(&file)).unwrap();
        if want != got {
            let line = want
                .lines()
                .zip(got.lines())
                .position(|(a, b)| a != b)
                .unwrap_or(0);
            panic!(
                "{name}/{file}: the app's target differs from ide-nvim's replica at line {}:\n  golden: {:?}\n  app:    {:?}",
                line + 1,
                want.lines().nth(line),
                got.lines().nth(line)
            );
        }
    }
}

#[test]
fn fixtures_translate_as_the_goldens_say() {
    for name in ["lazyvim", "kickstart", "initvim"] {
        let text = std::fs::read_to_string(data().join(name).join("dump.json")).unwrap();
        let r = translate(&Dump::parse(&text).unwrap(), &target());
        same(name, "", &r);
    }
    for (name, file) in [("kickstart", "init.lua"), ("initvim", "init.vim")] {
        let read = statics::read_file(&data().join(name).join("config").join(file)).unwrap();
        let mut r = translate(&read.dump, &target());
        r.source = format!("{file} (read without Neovim)");
        r.notes.extend(read.notes.iter().cloned());
        same(name, "static.", &r);
    }
}

/// Every line the import writes parses as a Vim line and applies without an error.
#[test]
fn imported_blocks_apply_cleanly() {
    let actions = actions();
    let names: Vec<&str> = actions
        .iter()
        .map(|n| n.strip_prefix("iridis::").unwrap_or(n))
        .collect();
    for name in ["lazyvim", "kickstart", "initvim"] {
        let block = std::fs::read_to_string(data().join(name).join("keymap.golden")).unwrap();
        let file = report::put_block(None, &crate::keymap::template(), &block).unwrap();
        let lines = crate::keymap::vim_lines(&file);
        assert!(!lines.is_empty(), "{name}");
        let mut vim = crate::vim::Vim::new();
        let errors = crate::editor::apply_keymap(&mut vim, &lines, &names);
        assert!(errors.is_empty(), "{name}: {errors:?}");
        // The GPUI keymap parser leaves the whole block alone.
        let (_, gpui_errors) = crate::keymap::parse(&file);
        assert!(gpui_errors.is_empty(), "{name}: {gpui_errors:?}");
    }
    // init.vim's leader and options came through.
    let block = std::fs::read_to_string(data().join("initvim/keymap.golden")).unwrap();
    let file = report::put_block(None, &crate::keymap::template(), &block).unwrap();
    let mut vim = crate::vim::Vim::new();
    crate::editor::apply_keymap(&mut vim, &crate::keymap::vim_lines(&file), &names);
    assert_eq!(vim.leader(), crate::vim::Key::ch(','));
    assert_eq!(vim.options.shiftwidth, 4);
    assert_eq!(vim.options.timeoutlen, 500);
}

#[test]
fn the_target_knows_the_app() {
    let t = AppTarget::new(
        &actions(),
        Some(
            "iridis-keymap 1\n# >>> Imported from Neovim\nnmap <leader>x Save\n# <<< End of the Neovim import\nnmap <leader>ff ShowFiles\n",
        ),
        false,
    );
    assert!(t.is_action("QuickOpen"));
    assert!(!t.is_action("NoSuchAction"));
    assert!(t.ex("w") && t.ex("noh") && t.ex("m .+1") && !t.ex("Telescope"));
    assert_eq!(
        t.default_mapping(Mode::Normal, "<leader>ff").as_deref(),
        Some("QuickOpen")
    );
    assert_eq!(
        t.default_mapping(Mode::Visual, "<leader>cf").as_deref(),
        Some("FormatSelection")
    );
    assert_eq!(
        t.ide_key(Mode::Normal, "<C-p>"),
        Some(("QuickOpen".to_owned(), "Go to File".to_owned()))
    );
    assert_eq!(t.ide_key(Mode::Normal, "<C-w>"), None);
    assert_eq!(t.user_line(Mode::Normal, "<leader>ff"), Some(5));
    // Lines inside the import block are the import's own.
    assert_eq!(t.user_line(Mode::Normal, "<leader>x"), None);
    assert!(t.keys_ok("<C-w>h").is_ok());
    let mac = AppTarget::new(&actions(), None, true);
    assert_eq!(mac.ide_key(Mode::Normal, "<C-p>"), None);
}
