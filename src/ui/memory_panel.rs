use crate::{chromium::HeapSample, memory};

use super::{
    glyph::Glyph,
    popup::{self, Choice, Row},
    *,
};

const PER_PAGE: usize = 8;
const REFRESH: u32 = 1;
const PREVIOUS: u32 = 2;
const NEXT: u32 = 3;
const TAB: u32 = 10;

pub(super) struct Request {
    page: usize,
    samples: BTreeMap<u64, (Option<HeapSample>, Option<HeapSample>)>,
}

impl App {
    pub(super) fn request_memory_panel(&mut self, page: usize) {
        let samples = self
            .tabs
            .iter()
            .filter_map(|tab| {
                let primary = tab.page.as_ref()?;
                Some((
                    tab.id,
                    (
                        primary.sample_heap(),
                        tab.split.as_ref().and_then(Page::sample_heap),
                    ),
                ))
            })
            .collect();
        self.memory_request = Some(Request { page, samples });
        if unsafe { SetTimer(self.window, MEMORY_TIMER, 300, None) } == 0 {
            self.show_memory_panel();
        }
    }

    pub(super) fn show_memory_panel(&mut self) {
        let Some(Request { mut page, samples }) = self.memory_request.take() else {
            return;
        };
        let mut tabs: Vec<_> = self
            .tabs
            .iter()
            .filter(|tab| !tab.settings && !tab.url.is_empty())
            .map(|tab| {
                let heap =
                    samples
                        .get(&tab.id)
                        .map_or_else(memory::TabHeap::default, |(left, right)| memory::TabHeap {
                            primary: left.as_ref().and_then(HeapSample::bytes),
                            secondary: right.as_ref().and_then(HeapSample::bytes),
                        });
                (
                    tab.id,
                    tab.title.clone(),
                    tab.page.is_some(),
                    self.tabs[self.active].id == tab.id,
                    heap,
                )
            })
            .collect();
        drop(samples);
        tabs.sort_by_key(|(_, _, loaded, _, heap)| std::cmp::Reverse((*loaded, heap.largest())));
        let last = tabs.len().saturating_sub(1) / PER_PAGE;
        page = page.min(last);
        let total = memory::process_summary();
        loop {
            let mut rows = vec![
                Row::item(0, format!("Memory panel  ·  {total}"), Glyph::Speed, "").disabled(true),
                Row::item(0, memory::RESIDENT_NOTE, Glyph::Info, "").disabled(true),
                Row::item(0, memory::HEAP_NOTE, Glyph::Info, "").disabled(true),
                Row::item(0, memory::SUSPENSION_NOTE, Glyph::Info, "").disabled(true),
                Row::Divider,
            ];
            let visible = tabs.iter().skip(page * PER_PAGE).take(PER_PAGE);
            for (slot, (_, title, loaded, active, heap)) in visible.enumerate() {
                let detail = if *loaded {
                    heap.label()
                } else {
                    "Unloaded".into()
                };
                rows.push(
                    Row::item(
                        TAB + slot as u32,
                        format!("{detail}  ·  {title}"),
                        Glyph::Tab,
                        if *active {
                            "Active"
                        } else if *loaded {
                            "Suspend"
                        } else {
                            ""
                        },
                    )
                    .disabled(*active || !*loaded),
                );
            }
            if tabs.is_empty() {
                rows.push(
                    Row::item(0, "No web pages in this window.", Glyph::Tab, "").disabled(true),
                );
            }
            rows.push(Row::Divider);
            if last > 0 {
                rows.extend([
                    Row::item(PREVIOUS, "Previous tabs", Glyph::Back, "").disabled(page == 0),
                    Row::item(NEXT, "More tabs", Glyph::Forward, "").disabled(page == last),
                ]);
            }
            rows.push(Row::item(REFRESH, "Refresh", Glyph::Reset, ""));
            match popup::show(self.window, self.layout().menu, rows, 480) {
                Some(Choice::Item(PREVIOUS)) => page = page.saturating_sub(1),
                Some(Choice::Item(NEXT)) => page = (page + 1).min(last),
                Some(Choice::Item(REFRESH)) => break,
                Some(Choice::Item(action)) if action >= TAB => {
                    if let Some((id, ..)) = tabs.get(page * PER_PAGE + (action - TAB) as usize) {
                        self.suspend_tab(*id);
                    }
                    break;
                }
                _ => return,
            }
        }
        self.request_memory_panel(page);
    }

    pub(super) fn suspend_tab(&mut self, id: u64) {
        if self.tabs[self.active].id == id {
            return;
        }
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id)
            && let Some(page) = tab.page.take()
        {
            if let Some(url) = web_url(&page.source()) {
                tab.url = url.into();
            }
            if let Some(side) = tab.split.take()
                && let Some(url) = web_url(&side.source())
            {
                tab.split_url = Some(url.into());
            }
            drop(page);
            self.repaint();
        }
    }
}
