//! Rich, ultra-lightweight HTML + basic CSS + table + image + form parser.
//! - `css.rs`: HTML entities, attributes, inline CSS / stylesheets, JSON-LD and image extraction
//! - `mod.rs`: document AST and block-level HTML parser

mod css;

use std::collections::HashMap;

pub(crate) use css::decode;
use css::{
    CssProps, attr, collapse_ws, extract_ld_json_texts, first_srcset_url, has_bool_attr,
    is_usable_img_url, parse_css_color, parse_inline_style, parse_stylesheet, pick_img_src,
};

#[derive(Clone, Debug, Default)]
pub struct Span {
    pub text: String,
    pub link: Option<String>,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub underline: bool,
    pub color: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct TableCell {
    pub text: String,
    pub link: Option<String>,
    pub is_header: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlKind {
    TextInput,
    Password,
    Submit,
}

#[derive(Clone, Debug)]
pub struct FormDef {
    pub action: String,
    pub method: String,
    pub hidden: Vec<(String, String)>,
}

#[derive(Clone, Debug)]
pub enum Kind {
    Normal,
    Heading(u8),
    List { ordered: Option<usize>, depth: u8 },
    Blockquote,
    CodeBlock,
    HorizontalRule,
    Image {
        src: String,
        alt: String,
        width: Option<u32>,
        height: Option<u32>,
        link: Option<String>,
    },
    TableRow {
        cells: Vec<TableCell>,
        is_header: bool,
    },
    NavBar,
    FormControl {
        form_id: usize,
        kind: ControlKind,
        name: String,
        value: String,
        placeholder: String,
    },
}

impl Default for Kind {
    fn default() -> Self {
        Kind::Normal
    }
}

#[derive(Clone, Debug, Default)]
pub struct Block {
    pub spans: Vec<Span>,
    pub kind: Kind,
    pub bg: Option<u32>,
    pub centered: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Document {
    pub title: String,
    pub description: String,
    pub blocks: Vec<Block>,
    pub forms: Vec<FormDef>,
    pub results: Vec<crate::search::Hit>,
}

pub fn parse(html: &str) -> Document {
    let mut doc = Document::default();
    let mut links: Vec<Option<String>> = Vec::new();
    let mut bold_depth = 0usize;
    let mut italic_depth = 0usize;
    let mut code_depth = 0usize;
    let mut underline_depth = 0usize;
    let mut pre_depth = 0usize;
    let mut nav_depth = 0usize;
    let mut quote_depth = 0usize;
    let mut hidden_root: Option<(String, usize)> = None;
    let mut picture_depth = 0usize;
    let mut picture_src: Option<String> = None;
    let mut og_title = String::new();
    let mut og_desc = String::new();
    let mut og_image = String::new();
    let mut ld_json_mode = false;
    let mut ld_json_buf = String::new();
    let mut ld_json_bufs: Vec<String> = Vec::new();
    let mut list_stack: Vec<Option<usize>> = Vec::new();
    let mut color_stack: Vec<Option<u32>> = Vec::new();
    let mut class_rules: HashMap<String, CssProps> = HashMap::new();

    let mut in_table_row = false;
    let mut row_cells: Vec<TableCell> = Vec::new();
    let mut row_has_header = false;
    let mut in_cell = false;
    let mut cell_is_header = false;
    let mut cell_text = String::new();
    let mut cell_link: Option<String> = None;

    let mut active_form: Option<usize> = None;
    let mut in_button = false;
    let mut button_text = String::new();
    let mut button_name = String::new();

    let mut title_mode = false;
    let mut style_mode = false;
    let mut style_buf = String::new();
    let mut skip: Option<String> = None;
    let mut current: Block = Block::default();

    let flush = |doc: &mut Document, current: &mut Block| {
        let has_content = !current.spans.is_empty()
            || matches!(
                current.kind,
                Kind::HorizontalRule
                    | Kind::Image { .. }
                    | Kind::TableRow { .. }
                    | Kind::FormControl { .. }
            );
        if has_content && doc.blocks.len() < 1600 {
            let take = std::mem::take(current);
            doc.blocks.push(take);
        } else {
            current.spans.clear();
        }
    };

    let bytes = html.as_bytes();
    let mut i = 0;
    let mut text_start = 0;

    while i < bytes.len() {
        if bytes[i] == b'<' {
            if text_start < i {
                let raw_chunk = &html[text_start..i];
                if ld_json_mode {
                    if ld_json_buf.len() < 32768 {
                        ld_json_buf.push_str(raw_chunk);
                    }
                } else if style_mode {
                    style_buf.push_str(raw_chunk);
                } else if title_mode {
                    let t = decode(raw_chunk);
                    doc.title.push_str(&collapse_ws(&t, false));
                } else if skip.is_none() && hidden_root.is_none() {
                    let decoded = decode(raw_chunk);
                    if in_button {
                        button_text.push_str(&collapse_ws(&decoded, false));
                    } else if in_cell {
                        let c = collapse_ws(&decoded, false);
                        if !c.trim().is_empty() {
                            if !cell_text.is_empty() {
                                cell_text.push(' ');
                            }
                            cell_text.push_str(c.trim());
                            if cell_link.is_none() {
                                cell_link = links.last().cloned().flatten();
                            }
                        }
                    } else {
                        let txt = collapse_ws(&decoded, pre_depth > 0);
                        let keep = if pre_depth > 0 {
                            !txt.is_empty()
                        } else {
                            !txt.trim().is_empty()
                        };
                        if keep {
                            let cur_link = links.last().cloned().flatten();
                            let cur_clr = color_stack.iter().rev().find_map(|c| *c);
                            if pre_depth > 0 {
                                current.kind = Kind::CodeBlock;
                            } else if nav_depth > 0 && matches!(current.kind, Kind::Normal) {
                                current.kind = Kind::NavBar;
                            } else if quote_depth > 0 && matches!(current.kind, Kind::Normal) {
                                current.kind = Kind::Blockquote;
                            }
                            current.spans.push(Span {
                                text: txt,
                                link: cur_link,
                                bold: bold_depth > 0,
                                italic: italic_depth > 0 || quote_depth > 0,
                                code: code_depth > 0 || pre_depth > 0,
                                underline: underline_depth > 0,
                                color: cur_clr,
                            });
                        }
                    }
                }
            }

            if html[i..].starts_with("<!--") {
                if let Some(end) = html[i + 4..].find("-->") {
                    i += 4 + end + 3;
                    text_start = i;
                    continue;
                }
            }

            let Some(rel_end) = html[i..].find('>') else {
                break;
            };
            let tag_raw = &html[i + 1..i + rel_end];
            let trimmed = tag_raw.trim();
            let is_close = trimmed.starts_with('/');
            let self_closing = trimmed.ends_with('/');
            let name_src = trimmed.trim_start_matches('/');
            let name: String = name_src
                .split(|c: char| c.is_ascii_whitespace() || c == '/')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();

            if ld_json_mode {
                if is_close && name == "script" {
                    ld_json_mode = false;
                    if !ld_json_buf.trim().is_empty() && ld_json_bufs.len() < 6 {
                        ld_json_bufs.push(std::mem::take(&mut ld_json_buf));
                    } else {
                        ld_json_buf.clear();
                    }
                }
                i += rel_end + 1;
                text_start = i;
                continue;
            }

            if style_mode {
                if is_close && name == "style" {
                    parse_stylesheet(&style_buf, &mut class_rules);
                    style_buf.clear();
                    style_mode = false;
                }
                i += rel_end + 1;
                text_start = i;
                continue;
            }

            if let Some(ref sk) = skip {
                if is_close && &name == sk {
                    skip = None;
                }
                i += rel_end + 1;
                text_start = i;
                continue;
            }

            if title_mode {
                if is_close && name == "title" {
                    doc.title = doc.title.trim().to_string();
                    title_mode = false;
                }
                i += rel_end + 1;
                text_start = i;
                continue;
            }

            if let Some((ref htag, ref mut depth)) = hidden_root {
                if is_close && &name == htag {
                    *depth = depth.saturating_sub(1);
                    if *depth == 0 {
                        hidden_root = None;
                    }
                } else if !is_close && !self_closing && !is_void_tag(&name) && &name == htag {
                    *depth += 1;
                }
                i += rel_end + 1;
                text_start = i;
                continue;
            }

            let mut elem_css = attr(tag_raw, "style")
                .map(|s| parse_inline_style(&s))
                .unwrap_or_default();
            if let Some(cls_attr) = attr(tag_raw, "class") {
                for cls in cls_attr.split_whitespace() {
                    if let Some(r) = class_rules.get(&cls.to_ascii_lowercase()) {
                        if r.hidden {
                            elem_css.hidden = true;
                        }
                        if elem_css.color.is_none() {
                            elem_css.color = r.color;
                        }
                        if r.bold {
                            elem_css.bold = true;
                        }
                    }
                }
            }
            if !is_close
                && (elem_css.hidden || has_bool_attr(tag_raw, "hidden"))
                && !is_void_tag(&name)
                && !self_closing
            {
                hidden_root = Some((name.clone(), 1));
                i += rel_end + 1;
                text_start = i;
                continue;
            }

            if !is_close {
                match name.as_str() {
                    "title" => title_mode = true,
                    "style" => {
                        style_mode = true;
                        style_buf.clear();
                    }
                    "script" => {
                        if !self_closing {
                            let is_ld = attr(tag_raw, "type")
                                .is_some_and(|t| t.to_ascii_lowercase().contains("ld+json"));
                            if is_ld {
                                ld_json_mode = true;
                                ld_json_buf.clear();
                            } else {
                                skip = Some(name.clone());
                            }
                        }
                    }
                    "svg" | "iframe" | "template" => {
                        if !self_closing {
                            skip = Some(name.clone());
                        }
                    }
                    "meta" => {
                        let mname = attr(tag_raw, "name").unwrap_or_default().to_ascii_lowercase();
                        let mprop = attr(tag_raw, "property").unwrap_or_default().to_ascii_lowercase();
                        if let Some(c) = attr(tag_raw, "content") {
                            if mname == "description" && doc.description.is_empty() {
                                doc.description = c;
                            } else if mprop == "og:title" && og_title.is_empty() {
                                og_title = c;
                            } else if (mprop == "og:description" || mname == "twitter:description")
                                && og_desc.is_empty()
                            {
                                og_desc = c;
                            } else if mprop == "og:image"
                                && og_image.is_empty()
                                && (c.starts_with("http://") || c.starts_with("https://"))
                            {
                                og_image = c;
                            }
                        }
                    }
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        flush(&mut doc, &mut current);
                        let lvl = name.as_bytes()[1] - b'0';
                        current.kind = Kind::Heading(lvl);
                        current.centered = elem_css.centered;
                        current.bg = elem_css.bg;
                    }
                    "p" | "div" | "section" | "article" | "main" | "footer" | "header" | "dl"
                    | "dd" | "details" | "figure" | "aside" | "address" => {
                        if nav_depth == 0 && !in_cell {
                            flush(&mut doc, &mut current);
                            current.kind = if quote_depth > 0 {
                                Kind::Blockquote
                            } else {
                                Kind::Normal
                            };
                            current.centered = elem_css.centered;
                            current.bg = elem_css.bg;
                        }
                    }
                    "dt" | "summary" | "caption" => {
                        if nav_depth == 0 && !in_cell {
                            flush(&mut doc, &mut current);
                            bold_depth += 1;
                        }
                    }
                    "figcaption" => {
                        if nav_depth == 0 && !in_cell {
                            flush(&mut doc, &mut current);
                            italic_depth += 1;
                        }
                    }
                    "picture" => {
                        if !self_closing {
                            picture_depth += 1;
                            picture_src = None;
                        }
                    }
                    "source" => {
                        if picture_depth > 0 && picture_src.is_none() {
                            if let Some(u) = attr(tag_raw, "srcset")
                                .and_then(|s| first_srcset_url(&s))
                                .or_else(|| attr(tag_raw, "src"))
                            {
                                if is_usable_img_url(&u) {
                                    picture_src = Some(u);
                                }
                            }
                        }
                    }
                    "nav" => {
                        flush(&mut doc, &mut current);
                        nav_depth += 1;
                        current.kind = Kind::NavBar;
                    }
                    "blockquote" => {
                        flush(&mut doc, &mut current);
                        quote_depth += 1;
                        current.kind = Kind::Blockquote;
                    }
                    "pre" => {
                        flush(&mut doc, &mut current);
                        pre_depth += 1;
                        current.kind = Kind::CodeBlock;
                    }
                    "ul" => {
                        if nav_depth == 0 {
                            flush(&mut doc, &mut current);
                            list_stack.push(None);
                        }
                    }
                    "ol" => {
                        if nav_depth == 0 {
                            flush(&mut doc, &mut current);
                            list_stack.push(Some(0));
                        }
                    }
                    "li" => {
                        if nav_depth > 0 {
                            if !current.spans.is_empty() {
                                current.spans.push(Span {
                                    text: " · ".into(),
                                    ..Default::default()
                                });
                            }
                        } else if !in_cell {
                            flush(&mut doc, &mut current);
                            let ordered = match list_stack.last_mut() {
                                Some(Some(n)) => {
                                    *n += 1;
                                    Some(*n)
                                }
                                _ => None,
                            };
                            current.kind = Kind::List {
                                ordered,
                                depth: list_stack.len().min(4) as u8,
                            };
                        }
                    }
                    "br" => {
                        if !in_cell {
                            if pre_depth > 0 {
                                current.spans.push(Span {
                                    text: "\n".into(),
                                    code: true,
                                    ..Default::default()
                                });
                            } else {
                                flush(&mut doc, &mut current);
                            }
                        }
                    }
                    "hr" => {
                        flush(&mut doc, &mut current);
                        current.kind = Kind::HorizontalRule;
                        flush(&mut doc, &mut current);
                    }
                    "a" => {
                        let href = attr(tag_raw, "href").filter(|h| !h.trim().is_empty());
                        links.push(href);
                    }
                    "b" | "strong" => bold_depth += 1,
                    "i" | "em" => italic_depth += 1,
                    "code" | "kbd" | "samp" | "tt" => code_depth += 1,
                    "u" => underline_depth += 1,
                    "span" | "font" => {
                        if elem_css.bold {
                            bold_depth += 1;
                        }
                        let c = elem_css
                            .color
                            .or_else(|| attr(tag_raw, "color").and_then(|v| parse_css_color(&v)));
                        color_stack.push(c);
                    }
                    "img" => {
                        let src = pick_img_src(tag_raw, picture_src.as_deref());
                        let alt = attr(tag_raw, "alt").unwrap_or_default();
                        let w = attr(tag_raw, "width").and_then(|v| {
                            v.trim_end_matches("px").parse::<u32>().ok()
                        });
                        let h = attr(tag_raw, "height").and_then(|v| {
                            v.trim_end_matches("px").parse::<u32>().ok()
                        });
                        let is_tracker = w.is_some_and(|x| x <= 2) || h.is_some_and(|y| y <= 2);
                        if !src.is_empty() && !is_tracker && !in_cell {
                            flush(&mut doc, &mut current);
                            current.kind = Kind::Image {
                                src,
                                alt,
                                width: w,
                                height: h,
                                link: links.last().cloned().flatten(),
                            };
                            flush(&mut doc, &mut current);
                        } else if !alt.is_empty() && in_cell {
                            cell_text.push_str(&alt);
                        }
                    }
                    "tr" => {
                        flush(&mut doc, &mut current);
                        in_table_row = true;
                        row_cells.clear();
                        row_has_header = false;
                    }
                    "td" | "th" => {
                        if in_table_row {
                            in_cell = true;
                            cell_is_header = name == "th";
                            if cell_is_header {
                                row_has_header = true;
                            }
                            cell_text.clear();
                            cell_link = None;
                        }
                    }
                    "form" => {
                        let action = attr(tag_raw, "action").unwrap_or_default();
                        let method = attr(tag_raw, "method")
                            .unwrap_or_else(|| "GET".into())
                            .to_ascii_uppercase();
                        let id = doc.forms.len();
                        doc.forms.push(FormDef {
                            action,
                            method,
                            hidden: Vec::new(),
                        });
                        active_form = Some(id);
                    }
                    "input" => {
                        let itype = attr(tag_raw, "type")
                            .unwrap_or_else(|| "text".into())
                            .to_ascii_lowercase();
                        let iname = attr(tag_raw, "name").unwrap_or_default();
                        let ival = attr(tag_raw, "value").unwrap_or_default();
                        let placeholder = attr(tag_raw, "placeholder")
                            .or_else(|| attr(tag_raw, "aria-label"))
                            .unwrap_or_default();
                        let fid = match active_form {
                            Some(id) => id,
                            None => {
                                if matches!(
                                    itype.as_str(),
                                    "text"
                                        | "search"
                                        | "email"
                                        | "url"
                                        | "tel"
                                        | "number"
                                        | "password"
                                        | "submit"
                                ) {
                                    let id = doc.forms.len();
                                    doc.forms.push(FormDef {
                                        action: String::new(),
                                        method: "GET".into(),
                                        hidden: Vec::new(),
                                    });
                                    id
                                } else {
                                    i += rel_end + 1;
                                    text_start = i;
                                    continue;
                                }
                            }
                        };
                        match itype.as_str() {
                            "hidden" => {
                                if !iname.is_empty() {
                                    if let Some(f) = doc.forms.get_mut(fid) {
                                        f.hidden.push((iname, ival));
                                    }
                                }
                            }
                            "submit" | "button" => {
                                flush(&mut doc, &mut current);
                                current.kind = Kind::FormControl {
                                    form_id: fid,
                                    kind: ControlKind::Submit,
                                    name: iname,
                                    value: if ival.is_empty() {
                                        "Submit".into()
                                    } else {
                                        ival
                                    },
                                    placeholder: String::new(),
                                };
                                flush(&mut doc, &mut current);
                            }
                            "text" | "search" | "email" | "url" | "tel" | "number" | "password" => {
                                flush(&mut doc, &mut current);
                                current.kind = Kind::FormControl {
                                    form_id: fid,
                                    kind: if itype == "password" {
                                        ControlKind::Password
                                    } else {
                                        ControlKind::TextInput
                                    },
                                    name: iname,
                                    value: ival,
                                    placeholder,
                                };
                                flush(&mut doc, &mut current);
                            }
                            _ => {}
                        }
                    }
                    "textarea" => {
                        if let Some(fid) = active_form {
                            let tname = attr(tag_raw, "name").unwrap_or_default();
                            let placeholder = attr(tag_raw, "placeholder")
                                .or_else(|| attr(tag_raw, "aria-label"))
                                .unwrap_or_default();
                            flush(&mut doc, &mut current);
                            current.kind = Kind::FormControl {
                                form_id: fid,
                                kind: ControlKind::TextInput,
                                name: tname,
                                value: String::new(),
                                placeholder,
                            };
                            flush(&mut doc, &mut current);
                        }
                    }
                    "button" => {
                        let btype = attr(tag_raw, "type")
                            .unwrap_or_else(|| "submit".into())
                            .to_ascii_lowercase();
                        if btype == "submit" && active_form.is_some() {
                            in_button = true;
                            button_text.clear();
                            button_name = attr(tag_raw, "name").unwrap_or_default();
                        } else if !self_closing && links.last().and_then(|l| l.as_ref()).is_none() {
                            skip = Some("button".into());
                        }
                    }
                    _ => {}
                }
            } else {
                match name.as_str() {
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" | "div" | "section"
                    | "article" | "main" | "header" | "footer" | "dl" | "dd" | "details"
                    | "figure" | "aside" | "address" => {
                        if nav_depth == 0 && !in_cell {
                            flush(&mut doc, &mut current);
                        }
                    }
                    "dt" | "summary" | "caption" => {
                        bold_depth = bold_depth.saturating_sub(1);
                        if nav_depth == 0 && !in_cell {
                            flush(&mut doc, &mut current);
                        }
                    }
                    "figcaption" => {
                        italic_depth = italic_depth.saturating_sub(1);
                        if nav_depth == 0 && !in_cell {
                            flush(&mut doc, &mut current);
                        }
                    }
                    "picture" => {
                        picture_depth = picture_depth.saturating_sub(1);
                        if picture_depth == 0 {
                            picture_src = None;
                        }
                    }
                    "nav" => {
                        nav_depth = nav_depth.saturating_sub(1);
                        flush(&mut doc, &mut current);
                    }
                    "blockquote" => {
                        quote_depth = quote_depth.saturating_sub(1);
                        flush(&mut doc, &mut current);
                    }
                    "pre" => {
                        pre_depth = pre_depth.saturating_sub(1);
                        flush(&mut doc, &mut current);
                    }
                    "ul" | "ol" => {
                        if nav_depth == 0 {
                            flush(&mut doc, &mut current);
                            list_stack.pop();
                        }
                    }
                    "li" => {
                        if nav_depth == 0 && !in_cell {
                            flush(&mut doc, &mut current);
                        }
                    }
                    "a" => {
                        links.pop();
                    }
                    "b" | "strong" => bold_depth = bold_depth.saturating_sub(1),
                    "i" | "em" => italic_depth = italic_depth.saturating_sub(1),
                    "code" | "kbd" | "samp" | "tt" => code_depth = code_depth.saturating_sub(1),
                    "u" => underline_depth = underline_depth.saturating_sub(1),
                    "span" | "font" => {
                        color_stack.pop();
                    }
                    "td" | "th" => {
                        if in_cell {
                            row_cells.push(TableCell {
                                text: cell_text.trim().to_string(),
                                link: cell_link.take(),
                                is_header: cell_is_header,
                            });
                            cell_text.clear();
                            in_cell = false;
                        }
                    }
                    "tr" => {
                        if in_table_row {
                            if in_cell {
                                row_cells.push(TableCell {
                                    text: cell_text.trim().to_string(),
                                    link: cell_link.take(),
                                    is_header: cell_is_header,
                                });
                                cell_text.clear();
                                in_cell = false;
                            }
                            if row_cells.iter().any(|c| !c.text.is_empty()) {
                                flush(&mut doc, &mut current);
                                current.kind = Kind::TableRow {
                                    cells: std::mem::take(&mut row_cells),
                                    is_header: row_has_header,
                                };
                                flush(&mut doc, &mut current);
                            }
                            in_table_row = false;
                        }
                    }
                    "button" => {
                        if in_button {
                            in_button = false;
                            if let Some(fid) = active_form {
                                let label = button_text.trim().to_string();
                                flush(&mut doc, &mut current);
                                current.kind = Kind::FormControl {
                                    form_id: fid,
                                    kind: ControlKind::Submit,
                                    name: std::mem::take(&mut button_name),
                                    value: if label.is_empty() {
                                        "Submit".into()
                                    } else {
                                        label
                                    },
                                    placeholder: String::new(),
                                };
                                flush(&mut doc, &mut current);
                            }
                            button_text.clear();
                        }
                    }
                    "form" => {
                        active_form = None;
                    }
                    _ => {}
                }
            }

            i += rel_end + 1;
            text_start = i;
            continue;
        }
        i += 1;
    }

    if text_start < bytes.len()
        && !title_mode
        && !style_mode
        && !ld_json_mode
        && skip.is_none()
        && hidden_root.is_none()
    {
        let txt = collapse_ws(&decode(&html[text_start..]), pre_depth > 0);
        if !txt.trim().is_empty() {
            current.spans.push(Span {
                text: txt,
                link: links.last().cloned().flatten(),
                ..Default::default()
            });
        }
    }
    flush(&mut doc, &mut current);

    if doc.title.is_empty() && !og_title.is_empty() {
        doc.title = og_title.clone();
    }
    if doc.description.is_empty() && !og_desc.is_empty() {
        doc.description = og_desc.clone();
    }
    let visible_chars: usize = doc
        .blocks
        .iter()
        .flat_map(|b| b.spans.iter())
        .map(|s| s.text.chars().count())
        .sum();
    if visible_chars < 140 {
        let has_heading = doc.blocks.iter().any(|b| matches!(b.kind, Kind::Heading(_)));
        let has_image = doc.blocks.iter().any(|b| matches!(b.kind, Kind::Image { .. }));
        if !has_heading && !og_title.is_empty() {
            doc.blocks.push(Block {
                kind: Kind::Heading(1),
                spans: vec![Span { text: og_title, ..Default::default() }],
                ..Default::default()
            });
        }
        if !has_image && !og_image.is_empty() {
            doc.blocks.push(Block {
                kind: Kind::Image {
                    src: og_image,
                    alt: doc.title.clone(),
                    width: None,
                    height: None,
                    link: None,
                },
                ..Default::default()
            });
        }
        let mut pushed_len = 0usize;
        let ld_texts = extract_ld_json_texts(&ld_json_bufs);
        for t in ld_texts {
            if pushed_len >= 4000 {
                break;
            }
            pushed_len += t.chars().count();
            doc.blocks.push(Block {
                spans: vec![Span { text: t, ..Default::default() }],
                ..Default::default()
            });
        }
        if pushed_len == 0 && !doc.description.is_empty() {
            doc.blocks.push(Block {
                spans: vec![Span { text: doc.description.clone(), ..Default::default() }],
                ..Default::default()
            });
        }
        doc.blocks.push(Block {
            spans: vec![Span {
                text: "This page requires JavaScript — Open in Full (Pro) mode".into(),
                link: Some("action:switch_to_pro".into()),
                bold: true,
                ..Default::default()
            }],
            ..Default::default()
        });
    }
    doc
}

fn is_void_tag(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_rich_elements() {
        let raw = r#"
        <html>
          <head>
            <title>Test &mdash; Page</title>
            <style>.hidden { display: none; }</style>
          </head>
          <body>
            <div class="hidden">Must not be shown!</div>
            <h1>Main Heading</h1>
            <p>This is <b>bold</b> and <a href="https://example.com">a link</a>.</p>
            <img src="https://example.com/logo.png" alt="Logo" width="200" height="80">
            <table>
              <tr><th>Name</th><th>Value</th></tr>
              <tr><td>RAM</td><td>6 MB</td></tr>
            </table>
            <form action="/search" method="GET">
              <input type="search" name="q" placeholder="Search...">
              <button type="submit">Go</button>
            </form>
          </body>
        </html>"#;
        let doc = parse(raw);
        assert_eq!(doc.title, "Test — Page");
        let all_text: String = doc
            .blocks
            .iter()
            .flat_map(|b| b.spans.iter().map(|s| s.text.as_str()))
            .collect();
        assert!(!all_text.contains("Must not be shown"));
        assert!(doc.blocks.iter().any(|b| matches!(b.kind, Kind::Heading(1))));
        assert!(doc.blocks.iter().any(|b| matches!(b.kind, Kind::Image { .. })));
        assert!(doc.blocks.iter().any(|b| matches!(b.kind, Kind::TableRow { .. })));
        assert_eq!(doc.forms.len(), 1);
        assert!(doc
            .blocks
            .iter()
            .any(|b| matches!(b.kind, Kind::FormControl { kind: ControlKind::TextInput, .. })));
        assert!(doc
            .blocks
            .iter()
            .any(|b| matches!(b.kind, Kind::FormControl { kind: ControlKind::Submit, .. })));
    }

    #[test]
    fn html_entities_decode() {
        assert_eq!(
            decode("Clean &ldquo;world&rdquo; &copy; 2026 &mdash; &eacute;"),
            "Clean “world” © 2026 — é"
        );
    }

    #[test]
    fn media_query_does_not_hide_content() {
        let raw = r#"
        <html><head><style>
          /* comment */
          @media print { .main { display: none; } }
          .ghost { display: none; }
        </style></head>
        <body>
          <div hidden><p>Unclosed hidden paragraph</div>
          <div class="ghost">Truly hidden</div>
          <div class="main">Visible article after @media</div>
          <noscript><p>Fallback content without JS</p></noscript>
          <picture>
            <source srcset="https://example.com/hero.webp 2x, https://example.com/hero1.jpg 1x">
            <img src="data:image/gif;base64,R0lGODlhAQABAIAAAP///wAAACH5BAEAAAAALAAAAAABAAEAAAICRAEAOw==" data-src="https://example.com/photo.jpg" alt="Photo">
          </picture>
        </body></html>"#;
        let doc = parse(raw);
        let text: String = doc
            .blocks
            .iter()
            .flat_map(|b| b.spans.iter().map(|s| s.text.as_str()))
            .collect::<Vec<_>>()
            .join(" ");
        assert!(text.contains("Visible article"));
        assert!(text.contains("Fallback content"));
        assert!(!text.contains("Unclosed hidden"));
        assert!(!text.contains("Truly hidden"));
        assert!(doc.blocks.iter().any(|b| matches!(
            &b.kind,
            Kind::Image { src, .. } if src == "https://example.com/photo.jpg"
        )));
    }

    #[test]
    fn spa_opengraph_and_jsonld_fallback() {
        let raw = r#"
        <html><head>
          <meta property="og:title" content="Headline Title">
          <meta property="og:description" content="Detailed summary for the article.">
          <meta property="og:image" content="https://example.com/cover.jpg">
          <script type="application/ld+json">
            {"@context":"https://schema.org","headline":"JSON-LD Headline","articleBody":"Long article body on this page."}
          </script>
        </head><body><div id="root"></div></body></html>"#;
        let doc = parse(raw);
        assert_eq!(doc.title, "Headline Title");
        let text: String = doc
            .blocks
            .iter()
            .flat_map(|b| b.spans.iter().map(|s| s.text.as_str()))
            .collect::<Vec<_>>()
            .join(" ");
        assert!(text.contains("JSON-LD Headline"));
        assert!(text.contains("Long article body"));
        assert!(doc.blocks.iter().any(|b| {
            b.spans
                .iter()
                .any(|s| s.link.as_deref() == Some("action:switch_to_pro"))
        }));
    }
}
