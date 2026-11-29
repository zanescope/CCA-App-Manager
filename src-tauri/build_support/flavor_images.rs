//! Build assets are public pixels or static SVG geometry. Never forward source files,
//! embedded metadata, script, external references or filesystem paths to the renderer.
use base64::{engine::general_purpose::STANDARD, Engine};
use roxmltree::{Document, Node, ParsingOptions};
use std::io::Cursor;

const INVALID: &str = "unsupported or unsafe brand image";

pub(super) fn data_url(bytes: &[u8]) -> Result<String, &'static str> {
    if bytes.len() > 512 * 1024 {
        return Err(INVALID);
    }
    let (mime, data) = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        ("image/png", png_pixels(bytes)?)
    } else {
        ("image/svg+xml", svg_geometry(bytes)?.into_bytes())
    };
    Ok(format!("data:{mime};base64,{}", STANDARD.encode(data)))
}

fn png_pixels(bytes: &[u8]) -> Result<Vec<u8>, &'static str> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_limits(png::Limits {
        bytes: 8 * 1024 * 1024,
    });
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|_| INVALID)?;
    let info = reader.info();
    if info.width > 512 || info.height > 512 || info.animation_control.is_some() {
        return Err(INVALID);
    }
    let mut pixels = vec![0; reader.output_buffer_size().ok_or(INVALID)?];
    let frame = reader.next_frame(&mut pixels).map_err(|_| INVALID)?;
    reader.finish().map_err(|_| INVALID)?;
    let mut result = Vec::new();
    let mut encoder = png::Encoder::new(&mut result, frame.width, frame.height);
    encoder.set_color(frame.color_type);
    encoder.set_depth(frame.bit_depth);
    let mut writer = encoder.write_header().map_err(|_| INVALID)?;
    writer
        .write_image_data(&pixels[..frame.buffer_size()])
        .map_err(|_| INVALID)?;
    writer.finish().map_err(|_| INVALID)?;
    Ok(result)
}

fn svg_geometry(bytes: &[u8]) -> Result<String, &'static str> {
    let doc = Document::parse_with_options(
        std::str::from_utf8(bytes).map_err(|_| INVALID)?,
        ParsingOptions {
            nodes_limit: 1024,
            ..ParsingOptions::default()
        },
    )
    .map_err(|_| INVALID)?;
    let root = doc.root_element();
    if root.tag_name().name() != "svg" || doc.descendants().any(|n| n.is_pi()) {
        return Err(INVALID);
    }
    let mut output = String::new();
    write_shape(root, 0, &mut output)?;
    Ok(output)
}

fn write_shape(node: Node<'_, '_>, depth: u8, out: &mut String) -> Result<(), &'static str> {
    const SVG: &str = "http://www.w3.org/2000/svg";
    let tag = node.tag_name();
    if depth > 24
        || tag.namespace() != Some(SVG)
        || !matches!(
            tag.name(),
            "svg" | "g" | "path" | "circle" | "ellipse" | "rect" | "line" | "polyline" | "polygon"
        )
    {
        return Err(INVALID);
    }
    out.push('<');
    out.push_str(tag.name());
    if depth == 0 {
        out.push_str(" xmlns=\"http://www.w3.org/2000/svg\"");
    }
    for a in node.attributes() {
        let v = a.value();
        let numeric = |c: u8| c.is_ascii_digit() || b" .,+-eE".contains(&c);
        let allowed = match a.name() {
            "viewBox" | "height" | "width" | "x" | "y" | "x1" | "x2" | "y1" | "y2" | "cx"
            | "cy" | "r" | "rx" | "ry" | "opacity" | "fill-opacity" | "stroke-opacity"
            | "stroke-width" | "stroke-miterlimit" | "stroke-dasharray" | "stroke-dashoffset"
            | "points" => v.bytes().all(numeric),
            "d" => v
                .bytes()
                .all(|c| numeric(c) || b"MmZzLlHhVvCcSsQqTtAa".contains(&c)),
            "transform" => v
                .bytes()
                .all(|c| numeric(c) || c.is_ascii_alphabetic() || matches!(c, b'(' | b')')),
            "fill" | "stroke" | "color" => {
                matches!(v, "none" | "currentColor" | "black" | "white")
                    || v.strip_prefix('#').is_some_and(|n| {
                        matches!(n.len(), 3 | 4 | 6 | 8) && n.bytes().all(|c| c.is_ascii_hexdigit())
                    })
            }
            "fill-rule" | "clip-rule" => matches!(v, "evenodd" | "nonzero"),
            "stroke-linecap" => matches!(v, "butt" | "round" | "square"),
            "stroke-linejoin" => matches!(v, "arcs" | "bevel" | "miter" | "miter-clip" | "round"),
            _ => false,
        };
        // Every accepted value has a closed alphabet excluding XML delimiters.
        if a.namespace().is_some() || v.is_empty() || !allowed {
            return Err(INVALID);
        }
        out.push(' ');
        out.push_str(a.name());
        out.push_str("=\"");
        out.push_str(v);
        out.push('"');
    }
    out.push('>');
    for child in node.children() {
        if child.is_element() {
            write_shape(child, depth + 1, out)?;
        } else if !(child.is_comment() || child.text().is_some_and(|v| v.trim().is_empty())) {
            return Err(INVALID);
        }
    }
    out.push_str("</");
    out.push_str(tag.name());
    out.push('>');
    Ok(())
}
