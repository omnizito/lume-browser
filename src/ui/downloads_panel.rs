use crate::chromium::{self, DownloadAction, DownloadState};

use super::{
    glyph::Glyph,
    popup::{self, Choice, Row},
    *,
};

const REFRESH: u32 = 1;
const CLEAR: u32 = 2;
const FOLDER: u32 = 3;
const ITEM: u32 = 100;
const OPEN: u32 = 0;
const SHOW: u32 = 1;
const PAUSE: u32 = 2;
const RESUME: u32 = 3;
const CANCEL: u32 = 4;
const SHOWN: usize = 12;
/// Chromium only advances downloads while the window's timer runs, so the panel reopens shortly
/// after an action instead of staying open over a paused engine.
const REOPEN_DELAY: u32 = 400;

impl App {
    pub(super) fn request_downloads_panel(&self) {
        if unsafe { SetTimer(self.window, DOWNLOADS_TIMER, REOPEN_DELAY, None) } == 0 {
            let _ = self.show_downloads_panel();
        }
    }

    pub(super) fn show_downloads_panel(&self) -> Result<()> {
        let list = chromium::downloads();
        let mut rows = vec![
            Row::item(0, "Downloads", Glyph::Download, "Ctrl+J").disabled(true),
            Row::Divider,
        ];
        for (index, entry) in list.iter().take(SHOWN).enumerate() {
            let base = ITEM + index as u32 * 8;
            let actions = match entry.state {
                DownloadState::Done => vec![
                    Row::item(base + OPEN, "Open", Glyph::Arrow, ""),
                    Row::item(base + SHOW, "Show in folder", Glyph::Download, ""),
                ],
                DownloadState::Active => vec![
                    Row::item(base + PAUSE, "Pause", Glyph::Minus, ""),
                    Row::item(base + CANCEL, "Cancel", Glyph::Close, ""),
                ],
                DownloadState::Paused => vec![
                    Row::item(base + RESUME, "Resume", Glyph::Forward, ""),
                    Row::item(base + CANCEL, "Cancel", Glyph::Close, ""),
                ],
                DownloadState::Canceled | DownloadState::Failed => Vec::new(),
            };
            let label = format!("{}  ·  {}", entry.name, entry.status());
            rows.push(if actions.is_empty() {
                Row::item(0, label, Glyph::Download, "").disabled(true)
            } else {
                Row::submenu(label, Glyph::Download, actions)
            });
        }
        if list.is_empty() {
            rows.push(
                Row::item(0, "No downloads in this session.", Glyph::Info, "").disabled(true),
            );
        }
        rows.extend([
            Row::Divider,
            Row::item(REFRESH, "Refresh", Glyph::Reset, ""),
            Row::item(CLEAR, "Clear finished", Glyph::Trash, "")
                .disabled(!list.iter().any(|entry| entry.finished())),
            Row::item(FOLDER, "Open Downloads folder", Glyph::Download, ""),
        ]);
        let choice = match popup::show(self.window, self.layout().menu, rows, 440) {
            Some(Choice::Item(choice)) => choice,
            _ => return Ok(()),
        };
        match choice {
            REFRESH => {}
            CLEAR => chromium::clear_finished_downloads(),
            FOLDER => return self.open_target("shell:Downloads"),
            choice if choice >= ITEM => {
                let Some(entry) = list.get(((choice - ITEM) / 8) as usize) else {
                    return Ok(());
                };
                match (choice - ITEM) % 8 {
                    OPEN => return self.open_target(&entry.path),
                    SHOW => return show_in_folder(&entry.path),
                    PAUSE => chromium::download_action(entry.id, DownloadAction::Pause),
                    RESUME => chromium::download_action(entry.id, DownloadAction::Resume),
                    CANCEL => chromium::download_action(entry.id, DownloadAction::Cancel),
                    _ => return Ok(()),
                }
            }
            _ => return Ok(()),
        }
        self.request_downloads_panel();
        Ok(())
    }
}

fn show_in_folder(path: &str) -> Result<()> {
    std::process::Command::new("explorer.exe")
        .arg(format!("/select,{path}"))
        .spawn()
        .context("Could not open the folder in Windows")?;
    Ok(())
}
