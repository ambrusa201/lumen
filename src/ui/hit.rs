//! Hit testing, UI geometry, context menu, and omnibox data structures.

use crate::app::state::State;
use crate::extstore;
use crate::net;
use crate::store;

use super::icons::Icon;
use super::popups::{MENU_ITEMS, PROFILE_ITEMS};
use super::{EngineMode, PAD, SCROLLBAR_W, TAB_W_DEFAULT, bar_h, sc, tab_h, top_h};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HoverTarget {
    None,
    Link(String),
    Button(i32),
    Tab(usize),
    TabClose(usize),
    NewTab,
    Bookmark(usize),
    BookmarkOverflowItem(usize),
    Form(usize),
    MenuItem(i32),
    ProfileItem(usize),
    ExtItem(usize),
    ContextItem(usize),
    OmniItem(usize),
    SpeedDial(usize),
    NewTabPill(usize),
    Scrollbar,
}

#[derive(Clone)]
pub struct OmniSuggestion {
    pub icon: Icon,
    pub label: String,
    pub url: String,
}

#[derive(Clone, Debug)]
pub enum ContextTarget {
    Tab(usize),
    Bookmark(usize),
    AddressBar,
    SpeedDial(usize),
    Link(String),
    Page,
}

impl ContextTarget {
    pub fn kind_str(&self) -> &'static str {
        match self {
            ContextTarget::Tab(_) => "tab",
            ContextTarget::Bookmark(_) => "bookmark",
            ContextTarget::AddressBar => "addressbar",
            ContextTarget::SpeedDial(_) => "speeddial",
            ContextTarget::Link(_) => "link",
            ContextTarget::Page => "page",
        }
    }
}

#[derive(Clone)]
pub struct ContextMenu {
    pub x: i32,
    pub y: i32,
    pub target: ContextTarget,
    pub items: Vec<(String, &'static str)>,
}

pub fn field_rect(w: i32, dpi: i32) -> (i32, i32) {
    let field_x = sc(130, dpi);
    let right_start = w - sc(206, dpi);
    let field_w = (right_start - field_x).max(sc(140, dpi));
    (field_x, field_w)
}

pub fn tab_width(count: usize, win_w: i32, dpi: i32) -> i32 {
    let brand_w = sc(40, dpi);
    let win_btns_w = sc(144, dpi);
    let th_px = tab_h(dpi);
    let def_w = sc(TAB_W_DEFAULT, dpi);
    if count <= 5 {
        def_w.min(
            ((win_w - brand_w - win_btns_w - th_px - 16) / count.max(1) as i32).max(sc(76, dpi)),
        )
    } else {
        let avail = (win_w - brand_w - win_btns_w - th_px - 16).max(sc(320, dpi));
        (avail / count as i32).clamp(sc(72, dpi), def_w)
    }
}

pub fn ext_popup_visible_count(dirs_len: usize, win_h: i32, dpi: i32) -> usize {
    let avail = (win_h - sc(180, dpi)).max(sc(160, dpi));
    let max_fit = (avail / sc(32, dpi)).clamp(4, 14) as usize;
    dirs_len.min(max_fit)
}

pub fn visible_bookmarks_count(bookmarks: &[store::Bookmark], w: i32, dpi: i32) -> usize {
    let mut bx = PAD;
    let right_reserve = sc(376, dpi);
    let mut cnt = 0usize;
    for b in bookmarks {
        let tw = sc((b.label.chars().count() as i32 * 7 + 28).min(164), dpi);
        if bx + tw > w - right_reserve {
            break;
        }
        cnt += 1;
        bx += tw + 6;
    }
    cnt
}

pub fn bookmark_bar_hit(bookmarks: &[store::Bookmark], w: i32, dpi: i32, x: i32) -> HoverTarget {
    let mut bx = PAD;
    for (i, b) in bookmarks.iter().enumerate() {
        let tw = sc((b.label.chars().count() as i32 * 7 + 28).min(164), dpi);
        if bx + tw > w - sc(376, dpi) {
            break;
        }
        if x >= bx && x < bx + tw {
            return HoverTarget::Bookmark(i);
        }
        bx += tw + 6;
    }
    if visible_bookmarks_count(bookmarks, w, dpi) < bookmarks.len()
        && x >= w - sc(368, dpi)
        && x < w - sc(332, dpi)
    {
        return HoverTarget::Button(34); // Bookmark overflow (ChevronRight)
    }
    if x >= w - sc(324, dpi) && x < w - sc(242, dpi) {
        return HoverTarget::Button(30); // RAM pill -> trim_mem
    }
    if x >= w - sc(240, dpi) && x < w - sc(168, dpi) {
        return HoverTarget::Button(31); // Import
    }
    if x >= w - sc(166, dpi) && x < w - sc(76, dpi) {
        return HoverTarget::Button(32); // Store / Extensions
    }
    if x >= w - sc(74, dpi) && x < w - sc(8, dpi) {
        return HoverTarget::Button(33); // Settings
    }
    HoverTarget::None
}

pub fn hit_test(s: &State, x: i32, y: i32) -> HoverTarget {
    let w = s.size.0;
    let h = s.size.1;
    let dpi = s.dpi;
    let th_px = tab_h(dpi);
    let bh_px = bar_h(dpi);
    let top = top_h(dpi);

    if let Some(cm) = &s.context_menu {
        let cm_w = sc(244, dpi);
        let row_h = sc(28, dpi);
        let mh = cm.items.len() as i32 * row_h + 12;
        if x >= cm.x && x < cm.x + cm_w && y >= cm.y && y < cm.y + mh {
            let idx = ((y - cm.y - 6) / row_h).max(0) as usize;
            if idx < cm.items.len() {
                return HoverTarget::ContextItem(idx);
            }
        }
    }

    if s.ext_popup_open {
        let px = w - sc(320, dpi);
        let py = th_px + bh_px;
        let rows = ext_popup_visible_count(s.ext_cache.len(), s.size.1, dpi) + 2;
        let ph = sc(64, dpi) + rows as i32 * sc(32, dpi) + 12;
        if x >= px && x < w - 8 && y >= py && y < py + ph {
            if y >= py + sc(64, dpi) {
                let idx = ((y - py - sc(64, dpi)) / sc(32, dpi)) as usize;
                if idx < rows {
                    return HoverTarget::ExtItem(idx);
                }
            }
            return HoverTarget::None;
        }
    }

    if s.profile_open {
        let px = w - sc(284, dpi);
        let py = th_px + bh_px;
        let ph = sc(84, dpi) + PROFILE_ITEMS.len() as i32 * sc(32, dpi) + 12;
        if x >= px && x < w - 8 && y >= py && y < py + ph {
            if y >= py + sc(84, dpi) {
                let idx = ((y - py - sc(84, dpi)) / sc(32, dpi)) as usize;
                if idx < PROFILE_ITEMS.len() {
                    return HoverTarget::ProfileItem(idx);
                }
            }
            return HoverTarget::None;
        }
    }

    if s.menu_open {
        let row_h = sc(28, dpi);
        let mh = MENU_ITEMS.len() as i32 * row_h + 16;
        if x >= w - sc(246, dpi) && x <= w - 8 && y >= th_px + bh_px && y < th_px + bh_px + mh {
            let idx = (y - th_px - bh_px - 8) / row_h;
            if idx >= 0 && (idx as usize) < MENU_ITEMS.len() {
                return HoverTarget::MenuItem(idx);
            }
        }
    }

    if s.bm_overflow_open {
        let vis_cnt = visible_bookmarks_count(&s.bookmarks, w, dpi);
        let extra = s.bookmarks.len().saturating_sub(vis_cnt).min(14);
        let row_h = sc(30, dpi);
        let px = (w - sc(380, dpi)).clamp(8, w - sc(260, dpi));
        let py = top;
        let ph = (extra + 1) as i32 * row_h + 12;
        if x >= px && x < px + sc(250, dpi) && y >= py && y < py + ph {
            if y >= py + 6 {
                let idx = ((y - py - 6) / row_h).max(0) as usize;
                if idx <= extra {
                    return HoverTarget::BookmarkOverflowItem(idx);
                }
            }
            return HoverTarget::None;
        }
    }

    if s.url_focus && !s.omni_suggestions.is_empty() {
        let (field_x, field_w) = field_rect(w, dpi);
        let oy = th_px + bh_px - 4;
        let row_h = sc(30, dpi);
        let oh = s.omni_suggestions.len() as i32 * row_h + 12;
        if x >= field_x && x < field_x + field_w && y >= oy && y < oy + oh {
            let idx = ((y - oy - 6) / row_h).max(0) as usize;
            if idx < s.omni_suggestions.len() {
                return HoverTarget::OmniItem(idx);
            }
        }
    }

    if y < th_px {
        if x < sc(38, dpi) {
            return HoverTarget::Button(43);
        }
        if x >= w - sc(46, dpi) {
            return HoverTarget::Button(42);
        }
        if x >= w - sc(92, dpi) {
            return HoverTarget::Button(41);
        }
        if x >= w - sc(138, dpi) {
            return HoverTarget::Button(40);
        }
        let bx0 = sc(40, dpi);
        let tw = tab_width(s.tabs.len(), w, dpi);
        for i in 0..s.tabs.len() {
            let tx = bx0 + i as i32 * tw;
            if x >= tx && x < tx + tw {
                if x >= tx + tw - sc(24, dpi) {
                    return HoverTarget::TabClose(i);
                }
                return HoverTarget::Tab(i);
            }
        }
        let nx = bx0 + s.tabs.len() as i32 * tw;
        if x >= nx && x < nx + th_px {
            return HoverTarget::NewTab;
        }
        return HoverTarget::None;
    }

    if y < th_px + bh_px {
        for (i, bx) in [10, 38, 66, 94].iter().enumerate() {
            let ix = sc(*bx, dpi);
            if x >= ix
                && x < ix + sc(26, dpi)
                && y >= th_px + sc(8, dpi)
                && y < th_px + sc(36, dpi)
            {
                return HoverTarget::Button(i as i32);
            }
        }
        let (fx, fw) = field_rect(w, dpi);
        if x >= fx + fw - sc(28, dpi) && x < fx + fw - sc(4, dpi) {
            return HoverTarget::Button(20);
        }
        if s.tabs[s.active].url.starts_with("http")
            && x >= fx + fw - sc(92, dpi)
            && x < fx + fw - sc(30, dpi)
        {
            return HoverTarget::Button(21);
        }
        if extstore::detect_store_target(&s.tabs[s.active].url).is_some()
            && x >= fx + fw - sc(188, dpi)
            && x < fx + fw - sc(96, dpi)
        {
            return HoverTarget::Button(22);
        }
        if x >= w - sc(198, dpi) && x < w - sc(170, dpi) {
            return HoverTarget::Button(15);
        }
        if x >= w - sc(166, dpi) && x < w - sc(136, dpi) {
            return HoverTarget::Button(16);
        }
        if x >= w - sc(132, dpi) && x < w - sc(106, dpi) {
            return HoverTarget::Button(12);
        }
        if x >= w - sc(102, dpi) && x < w - sc(76, dpi) {
            return HoverTarget::Button(13);
        }
        if x >= w - sc(70, dpi) && x < w - sc(6, dpi) {
            return HoverTarget::Button(14);
        }
        return HoverTarget::None;
    }

    if y < top {
        return bookmark_bar_hit(&s.bookmarks, w, dpi, x);
    }

    if s.tabs[s.active].engine == EngineMode::Pro {
        return HoverTarget::None;
    }

    if x >= w - SCROLLBAR_W - 2 && y >= top && y < h {
        return HoverTarget::Scrollbar;
    }

    let t = &s.tabs[s.active];
    if t.url == "about:blank" {
        for (i, r) in s.speed_dial_rects.iter().enumerate() {
            if x >= r.0 && x < r.2 && y >= r.1 && y < r.3 {
                return HoverTarget::SpeedDial(i);
            }
        }
        for (i, r) in s.newtab_pill_rects.iter().enumerate() {
            if x >= r.0 && x < r.2 && y >= r.1 && y < r.3 {
                return HoverTarget::NewTabPill(i);
            }
        }
        return HoverTarget::None;
    }

    for r in &s.hit_regions {
        if x >= r.0 && x < r.2 && y >= r.1 && y < r.3 {
            return HoverTarget::Link(r.4.clone());
        }
    }

    let py = y - top - 26 + t.scroll;
    for fb in &t.form_boxes {
        if x >= fb.x && x < fb.x + fb.w && py >= fb.y && py < fb.y + fb.h {
            return HoverTarget::Form(fb.block_idx);
        }
    }
    for ib in &t.image_boxes {
        if let Some(link) = &ib.link {
            if x >= ib.x && x < ib.x + ib.w && py >= ib.y && py < ib.y + ib.h {
                return HoverTarget::Link(net::resolve(&t.final_url, link));
            }
        }
    }
    for tr in &t.table_rows {
        if py >= tr.y && py < tr.y + tr.h {
            for (cx, cw, _, link, _) in &tr.cells {
                if let Some(l) = link {
                    if x >= *cx && x < cx + cw {
                        return HoverTarget::Link(net::resolve(&t.final_url, l));
                    }
                }
            }
        }
    }
    for line in &t.lines {
        if py >= line.y && py < line.y + line.h {
            for run in &line.runs {
                if let Some(l) = &run.link {
                    if x >= run.x && x <= run.x + run.w + 4 {
                        let resolved = if l.starts_with("action:") || l.starts_with("lumen://") {
                            l.clone()
                        } else {
                            net::resolve(&t.final_url, l)
                        };
                        return HoverTarget::Link(resolved);
                    }
                }
            }
        }
    }

    HoverTarget::None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bookmark_overflow_and_settings_do_not_collide() {
        let mut bms = Vec::new();
        for i in 0..16 {
            bms.push(store::Bookmark {
                label: format!("Bookmark Long Name {i}"),
                url: format!("https://example{i}.com/"),
            });
        }
        let w = 1280;
        let dpi = 96;
        assert!(visible_bookmarks_count(&bms, w, dpi) < bms.len());
        // Overflow button: Button(34), not Button(33)
        assert_eq!(bookmark_bar_hit(&bms, w, dpi, w - 350), HoverTarget::Button(34));
        // Settings button: Button(33)
        assert_eq!(bookmark_bar_hit(&bms, w, dpi, w - 40), HoverTarget::Button(33));
        assert_eq!(bookmark_bar_hit(&bms, w, dpi, w - 120), HoverTarget::Button(32));
        assert_eq!(bookmark_bar_hit(&bms, w, dpi, w - 200), HoverTarget::Button(31));
        assert_eq!(bookmark_bar_hit(&bms, w, dpi, w - 280), HoverTarget::Button(30));
    }
}
