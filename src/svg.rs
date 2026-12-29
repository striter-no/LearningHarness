//! Helpers for the SVG-diagram agent: validation, sizing and saving generated figures.

use std::path::{Path, PathBuf};

/// Clean up a model-produced SVG and reject unsafe/unsupported constructs.
/// Returns the sanitized SVG markup and its intrinsic size (width, height).
pub fn validate_svg(raw: &str) -> Result<(String, f32, f32), String> {
    let trimmed = raw.trim();
    let mut text = if trimmed.starts_with("```") {
        let body = trimmed.trim_start_matches("```");
        let body = body.split_once('\n').map(|(_, rest)| rest).unwrap_or(body);
        body.trim_end_matches("```").trim().to_string()
    } else {
        trimmed.to_string()
    };
    if text.is_empty() {
        return Err("empty SVG".into());
    }
    let start = text.find("<svg").ok_or("SVG must start with an <svg ...> element")?;
    let end = text.rfind("</svg>").map(|i| i + 6).ok_or("SVG must end with </svg>")?;
    text = text[start..end].to_string();
    let lower = text.to_lowercase();
    if lower.contains("<script") || lower.contains("foreignobject") || lower.contains("javascript:") {
        return Err("SVG must be self-contained and must not contain scripts/foreignObject".into());
    }
    // Reject event-handler attributes (onclick=, onload=, ...).
    let mut search = 0usize;
    while let Some(pos) = lower[search..].find(" on") {
        let start = search + pos + 3;
        let end = lower[start..]
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .map(|i| start + i)
            .unwrap_or(lower.len());
        if end > start && lower[end..].trim_start().starts_with('=') {
            return Err("SVG must not contain event-handler attributes".into());
        }
        search = end.max(start);
    }
    if !text.contains("xmlns=") {
        if let Some(pos) = text.find("<svg") {
            let insert = pos + 4;
            text.insert_str(insert, " xmlns=\"http://www.w3.org/2000/svg\"");
        }
    }
    text = sanitize_text_tags(&text);
    text = soften_font_weights(&text);
    let (w, h) = svg_size(&text).unwrap_or((640.0, 400.0));
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 || w > 4000.0 || h > 4000.0 {
        return Err("SVG size must be positive and at most 4000px".into());
    }
    Ok((text, w, h))
}

/// Remove strokes from `<text>` tags (a stroke makes letters look bold/blurred in
/// the alpha-mask renderer) and provide sane readable defaults.
fn sanitize_text_tags(svg: &str) -> String {
    let mut out = String::with_capacity(svg.len());
    let mut rest = svg;
    while let Some(pos) = rest.find("<text") {
        // Make sure this is the text element, not e.g. <textPath>.
        let after = rest[pos + 5..].chars().next();
        if after.is_some_and(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            out.push_str(&rest[..pos + 5]);
            rest = &rest[pos + 5..];
            continue;
        }
        out.push_str(&rest[..pos]);
        let Some(end_rel) = rest[pos..].find('>') else {
            out.push_str(&rest[pos..]);
            return out;
        };
        let end = pos + end_rel;
        let tag = &rest[pos..=end];
        let mut tag = strip_attr(tag, "stroke");
        tag = strip_attr(&tag, "stroke-width");
        tag = strip_attr(&tag, "paint-order");
        tag = strip_attr(&tag, "stroke-linejoin");
        tag = strip_attr(&tag, "stroke-linecap");
        if !tag.to_lowercase().contains("font-family=") {
            tag = add_attr_before_close(&tag, "font-family=\"Inter, Arial, Helvetica, sans-serif\"");
        }
        if !tag.to_lowercase().contains("font-size=") {
            tag = add_attr_before_close(&tag, "font-size=\"15\"");
        }
        if !tag.to_lowercase().contains("font-weight=") {
            tag = add_attr_before_close(&tag, "font-weight=\"400\"");
        }
        if !tag.to_lowercase().contains("fill=") {
            tag = add_attr_before_close(&tag, "fill=\"black\"");
        }
        out.push_str(&tag);
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

fn strip_attr(tag: &str, name: &str) -> String {
    let lower = tag.to_lowercase();
    let needle = format!("{name}=");
    let needle_sp = format!(" {name}=");
    if let Some(mut pos) = lower.find(&needle_sp) {
        pos += 1;
        let mut out = String::with_capacity(tag.len());
        out.push_str(&tag[..pos - 1]);
        let rest = &tag[pos + name.len() + 1..];
        let rest = rest.trim_start();
        let rest = if let Some(quote) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') {
            rest[1..].find(quote).map(|i| &rest[i + 2..]).unwrap_or("")
        } else {
            rest.find(|c: char| c.is_whitespace() || c == '>' || c == '/').map(|i| &rest[i..]).unwrap_or("")
        };
        out.push_str(rest);
        return out;
    }
    if let Some(pos) = lower.find(&needle) {
        if pos == 0 || tag[..pos].ends_with(' ') {
            let rest = &tag[pos + needle.len()..];
            let rest = rest.trim_start();
            let rest = if let Some(quote) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') {
                rest[1..].find(quote).map(|i| &rest[i + 2..]).unwrap_or("")
            } else {
                rest.find(|c: char| c.is_whitespace() || c == '>' || c == '/').map(|i| &rest[i..]).unwrap_or("")
            };
            return format!("{}{}", &tag[..pos], rest);
        }
    }
    tag.to_string()
}

fn add_attr_before_close(tag: &str, attr: &str) -> String {
    let trimmed = tag.trim_end();
    let (head, tail) = if let Some(stripped) = trimmed.strip_suffix("/>") {
        (stripped, "/>")
    } else if let Some(stripped) = trimmed.strip_suffix('>') {
        (stripped, ">")
    } else {
        return tag.to_string();
    };
    format!("{} {}{}", head, attr, tail)
}

/// Clamp over-bold font weights (common from model-generated SVGs) to normal/medium.
fn soften_font_weights(svg: &str) -> String {
    let lower = svg.to_lowercase();
    let mut out = String::with_capacity(svg.len());
    let mut i = 0usize;
    while i < svg.len() {
        if let Some(rel) = lower[i..].find("font-weight") {
            let start = i + rel;
            out.push_str(&svg[i..start + 11]);
            let mut j = start + 11;
            while j < svg.len() {
                let ch = svg[j..].chars().next().unwrap();
                if !ch.is_whitespace() {
                    break;
                }
                out.push(ch);
                j += ch.len_utf8();
            }
            if j >= svg.len() || !(svg[j..].starts_with('=') || svg[j..].starts_with(':')) {
                i = j;
                continue;
            }
            out.push(svg[j..].chars().next().unwrap());
            j += 1;
            while j < svg.len() {
                let ch = svg[j..].chars().next().unwrap();
                if !ch.is_whitespace() {
                    break;
                }
                out.push(ch);
                j += ch.len_utf8();
            }
            let quote = svg[j..].chars().next().filter(|c| *c == '"' || *c == '\'');
            if let Some(q) = quote {
                out.push(q);
                j += q.len_utf8();
            }
            let value_start = j;
            while j < svg.len() {
                let ch = svg[j..].chars().next().unwrap();
                if Some(ch) == quote || (quote.is_none() && (ch.is_whitespace() || matches!(ch, ';' | '}' | '>'))) {
                    break;
                }
                j += ch.len_utf8();
            }
            let value = &svg[value_start..j];
            let normalized = match value.trim().to_lowercase().as_str() {
                "500" | "medium" => "500",
                "400" | "normal" => "400",
                _ => "400",
            };
            out.push_str(normalized);
            if let Some(q) = quote {
                if j < svg.len() && svg[j..].starts_with(q) {
                    out.push(q);
                    j += q.len_utf8();
                }
            }
            i = j;
        } else {
            out.push_str(&svg[i..]);
            break;
        }
    }
    out
}

/// Build a structured, readable SVG diagram from a model-provided JSON spec.
/// The layout measures and wraps text, sizes cards/boxes from the wrapped text
/// and spaces them with arrows so text never overlaps.
pub fn diagram_from_args(args: &serde_json::Value) -> Result<(String, f32, f32), String> {
    if let Some(diagram) = args.get("diagram").filter(|v| v.is_object()) {
        let svg = render_diagram(diagram)?;
        return validate_svg(&svg);
    }
    if let Some(svg) = args.get("svg").and_then(|v| v.as_str()) {
        return validate_svg(svg);
    }
    Err("provide either `diagram` (preferred structured layout) or `svg` markup".into())
}

struct Card {
    title: String,
    body: String,
    bullets: Vec<String>,
}

fn parse_card(value: &serde_json::Value) -> Option<Card> {
    if let Some(text) = value.as_str() {
        if text.trim().is_empty() {
            return None;
        }
        return Some(Card { title: String::new(), body: text.trim().to_string(), bullets: Vec::new() });
    }
    let obj = value.as_object()?;
    let title = obj.get("title").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let body = obj.get("text").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let bullets: Vec<String> = obj
        .get("items")
        .and_then(|v| v.as_array())
        .map(|items| items.iter().filter_map(|v| v.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();
    if title.is_empty() && body.is_empty() && bullets.is_empty() {
        None
    } else {
        Some(Card { title, body, bullets })
    }
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn text_width(s: &str, size: f32) -> f32 {
    s.chars()
        .map(|ch| if ch.is_whitespace() { 0.32 } else if ch.is_ascii() { 0.56 } else { 0.60 })
        .sum::<f32>()
        * size
}

fn split_long_word(word: &str, max_width: f32, size: f32, lines: &mut Vec<String>) -> String {
    let mut cur = String::new();
    for ch in word.chars() {
        let test = format!("{cur}{ch}");
        if text_width(&test, size) > max_width && !cur.is_empty() {
            lines.push(std::mem::take(&mut cur));
        }
        cur.push(ch);
    }
    cur
}

fn wrap_text(text: &str, max_width: f32, size: f32) -> Vec<String> {
    let max_width = max_width.max(size * 2.0);
    let mut lines = Vec::new();
    for paragraph in text.lines() {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let candidate = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if text_width(&candidate, size) <= max_width {
                line = candidate;
            } else if line.is_empty() {
                line = split_long_word(word, max_width, size, &mut lines);
            } else {
                lines.push(line.trim().to_string());
                if text_width(word, size) > max_width {
                    line = split_long_word(word, max_width, size, &mut lines);
                } else {
                    line = word.to_string();
                }
            }
        }
        if !line.trim().is_empty() {
            lines.push(line.trim().to_string());
        }
    }
    lines
}

fn card_body_lines(card: &Card, width: f32, size: f32) -> Vec<String> {
    let mut lines = Vec::new();
    if !card.bullets.is_empty() {
        for bullet in &card.bullets {
            let wrapped = wrap_text(bullet, width - 16.0, size);
            for (i, line) in wrapped.into_iter().enumerate() {
                lines.push(if i == 0 { format!("• {line}") } else { format!("  {line}") });
            }
        }
    }
    if !card.body.is_empty() {
        lines.extend(wrap_text(&card.body, width, size));
    }
    lines
}

fn svg_text(x: f32, y: f32, size: f32, weight: u16, anchor: &str, text: &str) -> String {
    format!(
        "<text x=\"{x:.1}\" y=\"{y:.1}\" font-family=\"Inter, Arial, Helvetica, sans-serif\" font-size=\"{size}\" font-weight=\"{weight}\" text-anchor=\"{anchor}\" fill=\"black\">{}</text>",
        escape_xml(text)
    )
}

fn svg_arrow_down(x: f32, y1: f32, y2: f32) -> String {
    if y2 - y1 < 12.0 {
        return String::new();
    }
    let tip = y2 - 2.0;
    format!(
        "<line x1=\"{x:.1}\" y1=\"{y1:.1}\" x2=\"{x:.1}\" y2=\"{:.1}\" stroke=\"black\" stroke-width=\"1.5\"/>\
         <polygon points=\"{:.1},{tip:.1} {:.1},{:.1} {:.1},{:.1}\" fill=\"black\"/>",
        tip - 7.0,
        x - 5.0,
        x + 5.0,
        tip - 9.0,
        x - 5.0,
        tip - 9.0
    )
}

fn svg_arrow_right(x1: f32, x2: f32, y: f32) -> String {
    if x2 - x1 < 12.0 {
        return String::new();
    }
    let tip = x2 - 2.0;
    format!(
        "<line x1=\"{x1:.1}\" y1=\"{y:.1}\" x2=\"{:.1}\" y2=\"{y:.1}\" stroke=\"black\" stroke-width=\"1.5\"/>\
         <polygon points=\"{tip:.1},{y:.1} {:.1},{:.1} {:.1},{:.1}\" fill=\"black\"/>",
        tip - 7.0,
        tip - 9.0,
        y - 5.0,
        tip - 9.0,
        y + 5.0
    )
}

fn render_diagram(spec: &serde_json::Value) -> Result<String, String> {
    let layout = spec.get("layout").and_then(|v| v.as_str()).unwrap_or("steps");
    match layout {
        "columns" | "comparison" | "cards" => render_columns(spec),
        "flow_horizontal" | "horizontal" => render_steps(spec, true),
        "layers" => render_layers(spec),
        "steps" | "flow_vertical" | "flow" | "vertical" => render_steps(spec, false),
        other => Err(format!("unknown diagram layout `{other}` (use steps, flow_horizontal, layers or columns)")),
    }
}

fn render_columns(spec: &serde_json::Value) -> Result<String, String> {
    let values = spec
        .get("columns")
        .and_then(|v| v.as_array())
        .or_else(|| spec.get("items").and_then(|v| v.as_array()))
        .ok_or("diagram layout `columns` requires a `columns` array")?;
    let cards: Vec<Card> = values.iter().filter_map(parse_card).collect();
    if cards.is_empty() {
        return Err("`columns` has no cards".into());
    }
    let margin = 36.0f32;
    let gap = 28.0f32;
    let cols = cards.len() as f32;
    let max_total = 1180.0f32;
    let card_w = ((max_total - margin * 2.0 - gap * (cols - 1.0)) / cols).clamp(200.0, 360.0);
    let body_size = 15.0f32;
    let title_size = 17.0f32;
    let line_h = 22.0f32;
    let title_lh = 24.0f32;
    let inner_w = card_w - 36.0;
    let mut prepared: Vec<(Vec<String>, Vec<String>, f32)> = Vec::new();
    for card in &cards {
        let title_lines = wrap_text(&card.title, inner_w - 16.0, title_size);
        let body_lines = card_body_lines(card, inner_w, body_size);
        let mut height = 20.0 + title_lines.len().max(1) as f32 * title_lh + 12.0;
        if !body_lines.is_empty() {
            height += 14.0 + body_lines.len() as f32 * line_h;
        }
        height += 16.0;
        prepared.push((title_lines, body_lines, height.max(110.0)));
    }
    let card_h = prepared.iter().map(|p| p.2).fold(110.0f32, f32::max);
    let width = margin * 2.0 + cols * card_w + (cols - 1.0) * gap;
    let height = margin * 2.0 + card_h + 10.0;
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {width:.0} {height:.0}\" width=\"{width:.0}\" height=\"{height:.0}\">"
    );
    for (i, (title_lines, body_lines, _)) in prepared.iter().enumerate() {
        let x = margin + i as f32 * (card_w + gap);
        let y = margin;
        svg.push_str(&format!(
            "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{card_w:.1}\" height=\"{card_h:.1}\" rx=\"12\" fill=\"none\" stroke=\"black\" stroke-width=\"1.5\"/>"
        ));
        let mut ty = y + 34.0;
        for line in title_lines {
            svg.push_str(&svg_text(x + 18.0, ty, title_size, 500, "start", line));
            ty += title_lh;
        }
        let divider_y = y + 20.0 + title_lines.len().max(1) as f32 * title_lh + 2.0;
        svg.push_str(&format!(
            "<line x1=\"{:.1}\" y1=\"{divider_y:.1}\" x2=\"{:.1}\" y2=\"{divider_y:.1}\" stroke=\"black\" stroke-width=\"1\"/>",
            x + 16.0,
            x + card_w - 16.0
        ));
        let mut by = divider_y + 28.0;
        for line in body_lines {
            svg.push_str(&svg_text(x + 18.0, by, body_size, 400, "start", line));
            by += line_h;
        }
    }
    svg.push_str("</svg>");
    Ok(svg)
}

fn render_steps(spec: &serde_json::Value, horizontal: bool) -> Result<String, String> {
    let values = spec
        .get("steps")
        .and_then(|v| v.as_array())
        .or_else(|| spec.get("items").and_then(|v| v.as_array()))
        .ok_or("diagram layout `steps` requires a `steps` array")?;
    let cards: Vec<Card> = values.iter().filter_map(parse_card).collect();
    if cards.is_empty() {
        return Err("`steps` has no items".into());
    }
    let margin = 36.0f32;
    let body_size = 15.0f32;
    let title_size = 17.0f32;
    let line_h = 22.0f32;
    let title_lh = 24.0f32;
    if horizontal {
        let n = cards.len() as f32;
        let gap = 44.0f32;
        let max_w = 1500.0f32;
        let box_w = ((max_w - margin * 2.0 - gap * (n - 1.0)) / n).clamp(170.0, 300.0);
        let inner_w = box_w - 32.0;
        let mut prepared = Vec::new();
        for card in &cards {
            let title_lines = wrap_text(&card.title, inner_w - 12.0, title_size);
            let body_lines = card_body_lines(card, inner_w, body_size);
            let mut h = 20.0 + title_lines.len().max(1) as f32 * title_lh;
            if !body_lines.is_empty() {
                h += 8.0 + body_lines.len() as f32 * line_h;
            }
            h += 18.0;
            prepared.push((title_lines, body_lines, h.max(88.0)));
        }
        let box_h = prepared.iter().map(|p| p.2).fold(88.0f32, f32::max);
        let width = margin * 2.0 + n * box_w + (n - 1.0) * gap;
        let height = box_h + margin * 2.0;
        let mut svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {width:.0} {height:.0}\" width=\"{width:.0}\" height=\"{height:.0}\">"
        );
        for (i, (title_lines, body_lines, _)) in prepared.iter().enumerate() {
            let x = margin + i as f32 * (box_w + gap);
            let y = margin;
            svg.push_str(&format!(
                "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{box_w:.1}\" height=\"{box_h:.1}\" rx=\"12\" fill=\"none\" stroke=\"black\" stroke-width=\"1.5\"/>"
            ));
            let mut ty = y + 34.0;
            for line in title_lines {
                svg.push_str(&svg_text(x + 16.0, ty, title_size, 500, "start", line));
                ty += title_lh;
            }
            if !body_lines.is_empty() {
                ty += 6.0;
            }
            for line in body_lines {
                svg.push_str(&svg_text(x + 16.0, ty, body_size, 400, "start", line));
                ty += line_h;
            }
            if i + 1 < prepared.len() {
                svg.push_str(&svg_arrow_right(x + box_w, x + box_w + gap, y + box_h / 2.0));
            }
        }
        svg.push_str("</svg>");
        Ok(svg)
    } else {
        let width = 840.0f32;
        let box_w = width - margin * 2.0;
        let inner_w = box_w - 36.0;
        let gap = 40.0f32;
        let mut prepared = Vec::new();
        for card in &cards {
            let title_lines = wrap_text(&card.title, inner_w - 12.0, title_size);
            let body_lines = card_body_lines(card, inner_w, body_size);
            let mut h = 20.0 + title_lines.len().max(1) as f32 * title_lh;
            if !body_lines.is_empty() {
                h += 8.0 + body_lines.len() as f32 * line_h;
            }
            h += 18.0;
            prepared.push((title_lines, body_lines, h.max(84.0)));
        }
        let total: f32 = prepared.iter().map(|p| p.2).sum::<f32>() + gap * (prepared.len().saturating_sub(1)) as f32;
        let height = total + margin * 2.0;
        let mut svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {width:.0} {height:.0}\" width=\"{width:.0}\" height=\"{height:.0}\">"
        );
        let mut y = margin;
        for (i, (title_lines, body_lines, h)) in prepared.iter().enumerate() {
            let x = margin;
            svg.push_str(&format!(
                "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{box_w:.1}\" height=\"{h:.1}\" rx=\"12\" fill=\"none\" stroke=\"black\" stroke-width=\"1.5\"/>"
            ));
            let mut ty = y + 34.0;
            for line in title_lines {
                svg.push_str(&svg_text(x + 18.0, ty, title_size, 500, "start", line));
                ty += title_lh;
            }
            if !body_lines.is_empty() {
                ty += 6.0;
            }
            for line in body_lines {
                svg.push_str(&svg_text(x + 18.0, ty, body_size, 400, "start", line));
                ty += line_h;
            }
            let next_y = y + h + gap;
            if i + 1 < prepared.len() {
                svg.push_str(&svg_arrow_down(x + box_w / 2.0, y + h + 2.0, next_y));
            }
            y = next_y;
        }
        svg.push_str("</svg>");
        Ok(svg)
    }
}

fn render_layers(spec: &serde_json::Value) -> Result<String, String> {
    let values = spec
        .get("layers")
        .and_then(|v| v.as_array())
        .or_else(|| spec.get("steps").and_then(|v| v.as_array()))
        .ok_or("diagram layout `layers` requires a `layers` array")?;
    let mut as_steps = serde_json::Map::new();
    as_steps.insert("layout".into(), serde_json::json!("steps"));
    as_steps.insert("steps".into(), serde_json::Value::Array(values.clone()));
    render_steps(&serde_json::Value::Object(as_steps), false)
}

/// Intrinsic size from width/height or the viewBox.
pub fn svg_size(svg: &str) -> Option<(f32, f32)> {
    fn attr(tag: &str, name: &str) -> Option<f32> {
        let start = tag.find(&format!("{name}=\""))? + name.len() + 2;
        let rest = &tag[start..];
        let end = rest.find('"')?;
        let value = rest[..end].trim();
        let number: String = value.chars().take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-').collect();
        let n: f32 = number.parse().ok()?;
        Some(if value.ends_with("mm") { n * 96.0 / 25.4 } else if value.ends_with("in") { n * 96.0 } else { n })
    }
    let open = svg.find("<svg")?;
    let tag = &svg[open..svg[open..].find('>')? + open];
    if let (Some(w), Some(h)) = (attr(tag, "width"), attr(tag, "height")) {
        if w > 0.0 && h > 0.0 {
            return Some((w, h));
        }
    }
    let vb_start = tag.find("viewBox=\"")? + 9;
    let vb_end = tag[vb_start..].find('"')? + vb_start;
    let parts: Vec<f32> = tag[vb_start..vb_end]
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse().ok())
        .collect();
    if parts.len() == 4 && parts[2] > 0.0 && parts[3] > 0.0 {
        Some((parts[2], parts[3]))
    } else {
        None
    }
}

pub fn slug_file(title: &str) -> String {
    let mut out = String::new();
    let mut last_sep = false;
    for ch in title.trim().chars() {
        if ch.is_alphanumeric() {
            out.push(ch);
            last_sep = false;
        } else if !out.is_empty() && !last_sep {
            out.push('-');
            last_sep = true;
        }
        if out.chars().count() >= 48 {
            break;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() { "diagram".into() } else { trimmed }
}

/// Save a generated SVG into `dir`; returns the file name.
pub fn save_svg(dir: &Path, title: &str, svg: &str) -> Result<String, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create figures dir: {e}"))?;
    let stem = slug_file(title);
    let mut name = format!("{stem}.svg");
    let mut n = 2;
    while dir.join(&name).exists() {
        name = format!("{stem}-{n}.svg");
        n += 1;
    }
    std::fs::write(dir.join(&name), svg.as_bytes()).map_err(|e| format!("cannot save figure: {e}"))?;
    Ok(name)
}

pub fn figure_path(dir: &Path, name: &str) -> Option<PathBuf> {
    let name = name.trim();
    if name.is_empty() || name.contains('/') || name.contains('\\') || name.contains("..") {
        return None;
    }
    Some(dir.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_svg_and_rejects_scripts() {
        let (svg, w, h) = validate_svg("<svg viewBox=\"0 0 200 100\"><circle cx=\"50\" cy=\"50\" r=\"20\"/></svg>").unwrap();
        assert!(svg.contains("xmlns="));
        assert_eq!((w, h), (200.0, 100.0));
        assert!(validate_svg("<svg><script>alert(1)</script></svg>").is_err());
    }

    #[test]
    fn reads_size_from_width_height() {
        assert_eq!(svg_size("<svg width=\"320\" height=\"180\" viewBox=\"0 0 640 360\"></svg>"), Some((320.0, 180.0)));
    }

    #[test]
    fn softens_bold_text_and_removes_text_stroke() {
        let (svg, _, _) = validate_svg("<svg viewBox=\"0 0 200 100\"><text x=\"10\" y=\"20\" font-weight=\"700\" stroke=\"black\" stroke-width=\"2\">Hi</text></svg>").unwrap();
        assert!(svg.contains("font-weight=\"400\""), "{svg}");
        assert!(!svg.contains("font-weight=\"700\""), "{svg}");
        assert!(!svg.contains("stroke=\"black\""), "{svg}");
    }

    #[test]
    fn structured_steps_diagram_wraps_long_text() {
        let args = serde_json::json!({
            "title": "Поток",
            "diagram": {
                "layout": "steps",
                "steps": [
                    {"title": "Дендрит", "text": "Очень длинный текст про то, как сигнал проходит через множество ветвей дендрита и суммируется в соме нейрона"},
                    {"title": "Аксон", "text": "Потенциал действия идёт к следующему нейрону"}
                ]
            }
        });
        let (svg, w, h) = diagram_from_args(&args).unwrap();
        assert!(svg.contains("viewBox="));
        assert!(svg.contains("font-weight=\"400\""));
        assert!(svg.contains("fill=\"none\" stroke=\"black\""));
        assert!(w > 300.0 && h > 200.0);
        assert!(svg.matches("<text ").count() >= 5, "expects wrapped lines");
    }

    #[test]
    fn structured_columns_diagram_has_no_filled_boxes() {
        let args = serde_json::json!({
            "title": "Сравнение",
            "diagram": {
                "layout": "comparison",
                "columns": [
                    {"title": "Тип A", "items": ["первое свойство", "второе свойство"]},
                    {"title": "Тип B", "items": ["другое свойство"]}
                ]
            }
        });
        let (svg, w, _) = diagram_from_args(&args).unwrap();
        assert!(svg.contains("fill=\"none\""));
        assert!(!svg.contains("font-weight=\"700\""));
        assert!(w >= 400.0);
    }
}
