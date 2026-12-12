use std::rc::Weak;

use super::*;

struct Drag {
    browser: Weak<Browser>,
    tab: Weak<Tab>,
    label: gtk::Label,
}

enum Target {
    Tabs(usize),
    Split(Rc<Tab>),
}

thread_local! {
    static DRAG: RefCell<Option<Drag>> = const { RefCell::new(None) };
}

fn targets() -> [gtk::TargetEntry; 1] {
    [gtk::TargetEntry::new(
        "application/x-lume-tab",
        gtk::TargetFlags::SAME_APP,
        0,
    )]
}

fn place_detached_window(window: &gtk::ApplicationWindow, x: i32, y: i32) {
    let Some(monitor) = gdk::Display::default().and_then(|display| display.monitor_at_point(x, y))
    else {
        return;
    };
    let area = monitor.workarea();
    let (width, height) = window.size();
    let width = width.min(area.width());
    let height = height.min(area.height());
    window.resize(width, height);
    window.move_(
        (x - 100).clamp(area.x(), area.x() + area.width() - width),
        (y - 25).clamp(area.y(), area.y() + area.height() - height),
    );
}

impl Browser {
    pub(super) fn connect_tab_drag(self: &Rc<Self>, tab: &Rc<Tab>, grab: &gtk::EventBox) {
        grab.drag_source_set(
            gdk::ModifierType::BUTTON1_MASK,
            &targets(),
            gdk::DragAction::MOVE,
        );
        let browser = Rc::downgrade(self);
        let tab = Rc::downgrade(tab);
        grab.connect_drag_begin(move |_, context| {
            let Some((source, current)) = browser.upgrade().zip(tab.upgrade()) else {
                return;
            };
            source.dismiss_suggestions();
            let label = gtk::Label::new(Some(&current.label.text()));
            label.set_max_width_chars(28);
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            let chip = gtk::Button::new();
            chip.add(&label);
            chip.show_all();
            context.drag_set_icon_widget(&chip, 12, 12);
            DRAG.replace(Some(Drag {
                browser: browser.clone(),
                tab: tab.clone(),
                label,
            }));
        });
        grab.connect_drag_end(|_, _| {
            DRAG.take();
        });
        grab.connect_drag_failed(|_, _, result| {
            if result != gtk::DragResult::NoTarget {
                return glib::Propagation::Proceed;
            }
            let Some((source, tab)) = Self::drag_source() else {
                return glib::Propagation::Proceed;
            };
            let Some(pointer) = gdk::Display::default()
                .and_then(|display| display.default_seat())
                .and_then(|seat| seat.pointer())
            else {
                return glib::Propagation::Proceed;
            };
            let (_, x, y) = pointer.position();
            if source.window.application().is_some_and(|app| {
                app.windows().iter().any(|window| {
                    let (left, top) = window.position();
                    let (width, height) = window.size();
                    window.is_visible()
                        && (left..left + width).contains(&x)
                        && (top..top + height).contains(&y)
                })
            }) {
                return glib::Propagation::Proceed;
            }
            glib::idle_add_local_once(move || {
                if source.tab_index(&tab).is_none() {
                    return;
                }
                if let Some(destination) = source.new_chromium_window() {
                    place_detached_window(&destination.window, x, y);
                    let result = destination.accept_tab(&source, &tab, Target::Tabs(0));
                    if result.is_err() {
                        destination.window.close();
                        source.report(result);
                    }
                }
            });
            glib::Propagation::Stop
        });
    }

    pub(super) fn connect_tab_drop(self: &Rc<Self>) {
        self.window.drag_dest_set(
            gtk::DestDefaults::empty(),
            &targets(),
            gdk::DragAction::MOVE,
        );
        let browser = Rc::downgrade(self);
        self.window
            .connect_drag_motion(move |_, context, x, y, time| {
                let Some((destination, (source, tab))) = browser.upgrade().zip(Self::drag_source())
                else {
                    return false;
                };
                let target = destination.tab_drop_target(&source, &tab, x, y);
                DRAG.with_borrow(|drag| {
                    if let Some(drag) = drag {
                        if matches!(target, Some(Target::Split(_))) {
                            drag.label.set_text("Drop to split");
                        } else {
                            drag.label.set_text(&tab.label.text());
                        }
                    }
                });
                context.drag_status(
                    if target.is_some() {
                        gdk::DragAction::MOVE
                    } else {
                        gdk::DragAction::empty()
                    },
                    time,
                );
                true
            });
        let browser = Rc::downgrade(self);
        self.window
            .connect_drag_drop(move |_, context, x, y, time| {
                let accepted = browser.upgrade().zip(Self::drag_source()).and_then(
                    |(destination, (source, tab))| {
                        let target = destination.tab_drop_target(&source, &tab, x, y)?;
                        Some((destination, source, tab, target))
                    },
                );
                if let Some((destination, source, tab, target)) = accepted {
                    context.drag_finish(true, false, time);
                    glib::idle_add_local_once(move || {
                        if source.tab_index(&tab).is_some() && destination.window.is_visible() {
                            destination.report(destination.accept_tab(&source, &tab, target));
                        }
                    });
                } else {
                    context.drag_finish(false, false, time);
                }
                true
            });
    }

    fn drag_source() -> Option<(Rc<Browser>, Rc<Tab>)> {
        DRAG.with_borrow(|current| {
            let drag = current.as_ref()?;
            drag.browser.upgrade().zip(drag.tab.upgrade())
        })
    }

    fn tab_index(&self, tab: &Rc<Tab>) -> Option<usize> {
        self.tabs
            .borrow()
            .iter()
            .position(|other| Rc::ptr_eq(tab, other))
    }

    fn tab_drop_target(&self, source: &Self, dragged: &Rc<Tab>, x: i32, y: i32) -> Option<Target> {
        if self.private != source.private {
            return None;
        }
        let active = self.current()?;
        let (left, top) = active.frame.translate_coordinates(&self.window, 0, 0)?;
        let (_, strip_top) = self.notebook.translate_coordinates(&self.window, 0, 0)?;
        if (strip_top..top).contains(&y) {
            let tabs = self.tabs.borrow();
            let slot = tabs
                .iter()
                .position(|tab| {
                    self.notebook.tab_label(&tab.frame).is_some_and(|label| {
                        label
                            .translate_coordinates(&self.window, label.allocated_width() / 2, 0)
                            .is_some_and(|(center, _)| x < center)
                    })
                })
                .unwrap_or(tabs.len());
            return Some(Target::Tabs(slot));
        }
        let width = active.frame.allocated_width();
        if !(left + width * 2 / 3..left + width).contains(&x)
            || !(top..top + active.frame.allocated_height()).contains(&y)
            || dragged.split_url.borrow().is_some()
            || dragged
                .saved
                .borrow()
                .as_ref()
                .is_some_and(|saved| saved.split.is_some())
            || (dragged.view.borrow().is_none()
                && dragged
                    .saved
                    .borrow()
                    .as_ref()
                    .is_none_or(|saved| saved.url.is_empty()))
        {
            return None;
        }
        let available = |tab: &Rc<Tab>| {
            !Rc::ptr_eq(tab, dragged)
                && tab.split_url.borrow().is_none()
                && (tab.view.borrow().is_some()
                    || tab
                        .saved
                        .borrow()
                        .as_ref()
                        .is_some_and(|saved| !saved.url.is_empty() && saved.split.is_none()))
        };
        if available(&active) {
            return Some(Target::Split(active));
        }
        if Rc::ptr_eq(&active, dragged) {
            return self
                .tabs
                .borrow()
                .iter()
                .find(|tab| available(tab))
                .cloned()
                .map(Target::Split);
        }
        None
    }

    fn accept_tab(self: &Rc<Self>, source: &Rc<Self>, tab: &Rc<Tab>, target: Target) -> Result<()> {
        let original = source.tab_index(tab).context("The tab was closed")?;
        if let Target::Tabs(slot) = target
            && Rc::ptr_eq(self, source)
        {
            self.move_tab_position(tab, original, slot - usize::from(slot > original));
            return Ok(());
        }

        let saved = tab.snapshot();

        match target {
            Target::Tabs(slot) => {
                let placeholder = self.current().filter(|tab| {
                    self.tabs.borrow().len() == 1
                        && !tab.settings
                        && tab.view.borrow().is_none()
                        && tab.saved.borrow().is_none()
                        && tab.address_draft.borrow().is_empty()
                        && self.address.text().is_empty()
                });
                let moved = self.add_tab_with_saved(false, None);
                moved.pinned.set(saved.pinned);
                moved.update_badge();
                if saved.url.is_empty() {
                    let draft = if source
                        .current()
                        .is_some_and(|active| Rc::ptr_eq(&active, tab))
                    {
                        source.address.text().to_string()
                    } else {
                        tab.address_draft.borrow().clone()
                    };
                    moved.address_draft.replace(draft);
                } else {
                    self.navigate(&saved.url);
                    if moved.view.borrow().is_none() {
                        self.close_tab(&moved);
                        return Ok(());
                    }
                    if let Some(url) = saved.split
                        && let Err(error) = self.open_split(&url)
                    {
                        self.close_tab(&moved);
                        return Err(error);
                    }
                }
                let current = self.tabs.borrow().len() - 1;
                self.move_tab_position(&moved, current, slot.min(current));
                if let Some(placeholder) = placeholder {
                    self.close_tab(&placeholder);
                }
                if let Some(index) = self.notebook.current_page() {
                    self.update(index as usize, true);
                }
            }
            Target::Split(destination) => {
                let slot = self
                    .tab_index(&destination)
                    .context("The target tab was closed")?;
                ensure!(
                    destination.split.borrow().is_none(),
                    "This tab already has a split view."
                );
                self.notebook.set_current_page(Some(slot as u32));
                if destination.view.borrow().is_none() {
                    let saved = destination
                        .saved
                        .take()
                        .context("Open a page before starting split view")?;
                    self.navigate(&saved.url);
                    if destination.view.borrow().is_none() {
                        destination.saved.replace(Some(saved));
                        return Ok(());
                    }
                }
                self.open_split(&saved.url)?;
            }
        }
        self.window.present();
        if source.tabs.borrow().len() == 1 {
            source.add_tab(false);
            source.close_tab(tab);
            source.window.close();
        } else {
            source.close_tab(tab);
        }
        Ok(())
    }

    pub(super) fn move_tab_position(&self, tab: &Rc<Tab>, from: usize, to: usize) {
        let boundary = self.tabs.borrow().iter().filter(|t| t.pinned.get()).count();
        let to = if tab.pinned.get() {
            to.min(boundary.saturating_sub(1))
        } else {
            to.max(boundary)
        };
        if from == to {
            return;
        }
        {
            let mut tabs = self.tabs.borrow_mut();
            let moved = tabs.remove(from);
            tabs.insert(to, moved);
        }
        self.notebook.reorder_child(&tab.frame, Some(to as u32));
    }
}
