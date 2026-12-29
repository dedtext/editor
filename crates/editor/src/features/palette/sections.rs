//! The sections of the commands in the palette before a search.

use super::CommandRow;
use crate::window::{Command, Run, bar};

/// The most commands run last that lead the list.
const RECENT_ROWS: usize = 3;

/// The part of the list that has a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Section {
    Recent,
    /// The commands on the tab shown.
    Tab,
    Window,
}

/// The commands that show only among the recent ones until a search.
const SEARCH_ONLY: [Command; 16] = [
    Command::NewFile,
    Command::NewFolder,
    Command::Open,
    Command::OpenSettings,
    Command::ChangeLanguageMode,
    Command::ChangeLanguageServer,
    Command::ChangeFormatter,
    Command::StopLanguageServer,
    Command::RestartLanguageServer,
    Command::InstallLanguageServer,
    Command::ChangeTheme,
    Command::ChangeDecorations,
    Command::ChangeWorkspaceColor,
    Command::ChangeShortcuts,
    Command::ToggleSidebarTabs,
    Command::DockTab,
];

/// The commands of a view that arrange the window's tabs, and so belong to [`Section::Window`].
const TAB_LAYOUT: [Command; 4] =
    [Command::CloseTab, Command::SplitRight, Command::PopOutTab, Command::DockTab];

/// The commands that run on the window and yet act on the file shown.
const FILE_SHOWN: [Command; 8] = [
    Command::OpenDiff,
    Command::NextChange,
    Command::PreviousChange,
    Command::DiscardChanges,
    Command::ToggleWhitespace,
    Command::ToggleTypeHints,
    Command::ToggleStructureMarks,
    Command::ToggleLineWrap,
];

/// The commands that lead their section, in this order.
const FIRST: [Command; 15] = [
    Command::Settings,
    Command::GoTo,
    Command::Save,
    Command::RenameSymbol,
    Command::DescribeSymbol,
    Command::FormatCode,
    Command::RunAtCaret,
    Command::RunFile,
    Command::NextChange,
    Command::PreviousChange,
    Command::DiscardChanges,
    Command::ClearTerminal,
    Command::RestartTerminal,
    Command::RenameTerminal,
    Command::ChangeShell,
];

/// The commands that end their section, in this order.
const LAST: [Command; 5] = [
    Command::ReopenClosedTab,
    Command::ReopenClosedWindow,
    Command::CloseFolder,
    Command::CloseTab,
    Command::CloseWindow,
];

impl Section {
    fn from_command(command: Command) -> Section {
        let on_view = matches!(command.spec().run, Run::View(..)) && !TAB_LAYOUT.contains(&command);
        match on_view || FILE_SHOWN.contains(&command) {
            true => Section::Tab,
            false => Section::Window,
        }
    }
}

/// Orders the commands of a section by [`FIRST`], then as the menu bar does, then by [`LAST`].
fn place(command: Command) -> (usize, Option<usize>, (usize, u8)) {
    let first = FIRST.iter().position(|&c| c == command).unwrap_or(FIRST.len());
    let last = LAST.iter().position(|&c| c == command);
    let menu = command.spec().menu.map_or((bar::MENUS.len(), 0), |(title, place)| {
        let menu = bar::MENUS.iter().position(|&menu| menu == title);
        (menu.unwrap_or(bar::MENUS.len()), place)
    });
    (first, last, menu)
}

/// Lists each command of `rows` that can run in the order of its section.
///
/// The latest commands of `recent` that can run lead, and are not listed again in their section.
pub(crate) fn by_section<'a>(
    rows: &'a [CommandRow],
    recent: &[Command],
) -> Vec<(Section, &'a CommandRow)> {
    let runnable = |row: &&CommandRow| !row.choice.muted;
    let runnable_row =
        |&command: &Command| rows.iter().filter(runnable).find(|r| r.command == command);
    let mut found: Vec<_> = (recent.iter().filter_map(runnable_row).take(RECENT_ROWS))
        .map(|row| (Section::Recent, row))
        .collect();
    let leads = |command| found.iter().any(|(_, row)| row.command == command);
    let mut rest: Vec<_> = (rows.iter().filter(runnable))
        .filter(|row| !SEARCH_ONLY.contains(&row.command) && !leads(row.command))
        .map(|row| (Section::from_command(row.command), row))
        .collect();
    rest.sort_by_key(|&(section, row)| (section, place(row.command)));
    found.extend(rest);
    found
}
