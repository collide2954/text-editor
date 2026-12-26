//! The icon font of the window, which is made from SVG files.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use kurbo::{Affine, BezPath, Cap, CubicBez, Join, PathEl, Point, Stroke, StrokeOpts, stroke};
use write_fonts::tables::cmap::Cmap;
use write_fonts::tables::glyf::{Bbox, Contour, Glyf, GlyfLocaBuilder, Glyph, SimpleGlyph};
use write_fonts::tables::head::Head;
use write_fonts::tables::hhea::Hhea;
use write_fonts::tables::hmtx::{Hmtx, LongMetric};
use write_fonts::tables::loca::LocaFormat;
use write_fonts::tables::maxp::Maxp;
use write_fonts::tables::name::{Name, NameRecord};
use write_fonts::tables::os2::Os2;
use write_fonts::tables::post::Post;
use write_fonts::types::{FWord, Fixed, GlyphId, NameId, UfWord};
use write_fonts::{FontBuilder, OffsetMarker};

use crate::grammar::Result;

/// The SVG files, in the order of their characters in the font.
const ICONS: [&str; 7] = [
    "folder",
    "paper-sheet",
    "file-code",
    "image",
    "package",
    "media-playback-start",
    "media-playback-stop",
];
/// The character of the first icon, in the private use area of Unicode.
const FIRST: u32 = 0xe000;
const FAMILY: &str = "Text Editor Icons";
/// Width and height of an icon, in the pixels of the SVG file.
const SIDE: u16 = 16;
/// Units of the font for each pixel.
const UNITS: u16 = 64;
/// The font size of the window, at which an icon has the size of its SVG file.
const SIZE: u16 = 14;
/// The maximum distance of a curve in the font from the one in the SVG file, in pixels.
const ACCURACY: f64 = 0.005;

/// Writes the font with the icons of a folder.
pub fn write(folder: &Path, font: &Path) -> Result<usize> {
    fs::write(font, build(folder)?)?;
    Ok(ICONS.len())
}

/// Creates the font. The same icons always produce the same bytes.
fn build(folder: &Path) -> Result<Vec<u8>> {
    let mut outlines = vec![BezPath::new()];
    for name in ICONS {
        let path = folder.join(format!("{name}.svg"));
        let outline = fs::read_to_string(&path).map_err(Into::into).and_then(|svg| outline(&svg));
        outlines.push(outline.map_err(|error| format!("{}: {error}", path.display()))?);
    }
    let mut glyphs = GlyfLocaBuilder::new();
    let mut widths = Vec::new();
    let (mut all, mut points, mut contours) = (Bbox::default(), 0, 0);
    let side = SIDE * UNITS;
    for outline in &outlines {
        let glyph = if outline.is_empty() {
            glyphs.add_glyph(&Glyph::Empty)?;
            widths.push(LongMetric::new(side, 0));
            continue;
        } else {
            SimpleGlyph::from_bezpath(outline).map_err(|error| format!("{error:?}"))?
        };
        all = all.union(glyph.bbox);
        points = points.max(glyph.contours.iter().map(Contour::len).sum::<usize>());
        contours = contours.max(glyph.contours.len());
        widths.push(LongMetric::new(side, glyph.bbox.x_min));
        glyphs.add_glyph(&glyph)?;
    }
    let (glyf, loca, format): (Glyf, _, _) = glyphs.build();
    let count = u16::try_from(outlines.len())?;
    let height = i16::try_from(side)?;
    let head = Head {
        font_revision: Fixed::ONE,
        units_per_em: SIZE * UNITS,
        x_min: all.x_min,
        y_min: all.y_min,
        x_max: all.x_max,
        y_max: all.y_max,
        lowest_rec_ppem: SIZE,
        index_to_loc_format: i16::from(format == LocaFormat::Long),
        ..Head::default()
    };
    // The icon fills the height of the font, so that it is in the middle of a line.
    let hhea = Hhea {
        ascender: FWord::new(height),
        advance_width_max: UfWord::new(side),
        x_max_extent: FWord::new(all.x_max),
        caret_slope_rise: 1,
        number_of_h_metrics: count,
        ..Hhea::default()
    };
    let maxp = Maxp {
        num_glyphs: count,
        max_points: Some(u16::try_from(points)?),
        max_contours: Some(u16::try_from(contours)?),
        max_composite_points: Some(0),
        max_composite_contours: Some(0),
        max_zones: Some(2),
        max_twilight_points: Some(0),
        max_storage: Some(0),
        max_function_defs: Some(0),
        max_instruction_defs: Some(0),
        max_stack_elements: Some(0),
        max_size_of_instructions: Some(0),
        max_component_elements: Some(0),
        max_component_depth: Some(0),
    };
    let os2 = Os2 {
        x_avg_char_width: height,
        us_first_char_index: u16::try_from(FIRST)?,
        us_last_char_index: u16::try_from(FIRST)? + count - 2,
        s_typo_ascender: height,
        us_win_ascent: side,
        ..Os2::default()
    };
    let characters =
        (FIRST..).filter_map(char::from_u32).zip((1..u32::from(count)).map(GlyphId::new));
    let mut font = FontBuilder::new();
    font.add_table(&head)?.add_table(&hhea)?.add_table(&maxp)?.add_table(&os2)?;
    font.add_table(&Hmtx::new(widths, Vec::new()))?.add_table(&Cmap::from_mappings(characters)?)?;
    font.add_table(&glyf)?.add_table(&loca)?.add_table(&names())?;
    font.add_table(&Post::new_v2([".notdef"].into_iter().chain(ICONS)))?;
    Ok(font.build())
}

fn names() -> Name {
    let names = BTreeMap::from([
        (NameId::COPYRIGHT_NOTICE, "GNOME icon development kit, CC0 1.0"),
        (NameId::FAMILY_NAME, FAMILY),
        (NameId::SUBFAMILY_NAME, "Regular"),
        (NameId::UNIQUE_ID, FAMILY),
        (NameId::FULL_NAME, FAMILY),
        (NameId::VERSION_STRING, "Version 1.0"),
        (NameId::POSTSCRIPT_NAME, "TextEditorIcons"),
    ]);
    // Windows, Unicode, and English of the United States.
    let record = |(id, text): (NameId, &str)| {
        NameRecord::new(3, 1, 0x409, id, OffsetMarker::new(text.into()))
    };
    Name::new(names.into_iter().map(record).collect())
}

/// Returns the outline of the strokes in an SVG file, in the units of the font.
fn outline(svg: &str) -> Result<BezPath> {
    let other = ["<rect", "<circle", "<ellipse", "<line", "<poly", "<g", "<use", "transform="];
    if let Some(other) = other.iter().find(|other| svg.contains(**other)) {
        return Err(format!("{other} is not supported, only paths are").into());
    }
    let mut outline = BezPath::new();
    for element in svg.split("<path").skip(1) {
        let element = element.split('>').next().unwrap_or_default();
        let field = |name| attribute(element, name).ok_or_else(|| format!("a path lacks {name}"));
        if field("fill")? != "none" {
            return Err("a path is filled".into());
        }
        let join = if field("stroke-linejoin")? == "miter" { Join::Miter } else { Join::Round };
        let width = field("stroke-width")?.parse()?;
        let style = Stroke::new(width).with_caps(Cap::Round).with_join(join);
        let path = BezPath::from_svg(field("d")?)?;
        outline.extend(stroke(path, &style, &StrokeOpts::default(), ACCURACY));
    }
    if outline.is_empty() {
        return Err("no path".into());
    }
    // In a font, the vertical axis points up.
    let unit = f64::from(UNITS);
    let place = Affine::new([unit, 0.0, 0.0, -unit, 0.0, unit * f64::from(SIDE)]);
    Ok(quadratic(&(place * outline)))
}

/// Replaces the cubic curves of a path, because a TrueType font contains only quadratic ones.
fn quadratic(path: &BezPath) -> BezPath {
    let mut result = BezPath::new();
    let mut last = Point::ZERO;
    for element in path.elements() {
        match *element {
            PathEl::CurveTo(first, second, end) => {
                let curve = CubicBez::new(last, first, second, end);
                for (_, _, part) in curve.to_quads(ACCURACY * f64::from(UNITS)) {
                    result.quad_to(part.p1, part.p2);
                }
            }
            element => result.push(element),
        }
        last = element.end_point().unwrap_or(last);
    }
    result
}

/// Returns the value of an attribute of an XML element, in single or double quotes.
fn attribute<'a>(element: &'a str, name: &str) -> Option<&'a str> {
    let mut found = element.match_indices(name).filter_map(|(at, _)| {
        let value = element[at + name.len()..].strip_prefix('=')?;
        let is_whole = element[..at].ends_with(char::is_whitespace);
        let quote = value.chars().next().filter(|quote| is_whole && ['"', '\''].contains(quote))?;
        value[1..].split(quote).next()
    });
    found.next()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_font_of_this_repository_has_the_newest_icons() {
        let window = Path::new(env!("CARGO_MANIFEST_DIR")).join("../crates/text-editor");
        let font = fs::read(window.join("fonts/Icons.ttf")).unwrap();
        assert!(font == build(&window.join("icons")).unwrap(), "run cargo xtask icons");
    }

    #[test]
    fn a_line_becomes_an_outline_with_the_width_of_its_stroke() {
        let path = "fill='none' stroke-width=\"2\" stroke-linejoin='round' d='M 4 8 L 12 8'";
        let outline = outline(&format!("<svg id='a'><path id='d' {path}/></svg>")).unwrap();
        let bounds = kurbo::Shape::bounding_box(&outline);
        let sides = [bounds.x0, bounds.y0, bounds.x1, bounds.y1].map(|side| side / 64.0);
        for (side, expected) in sides.into_iter().zip([3.0, 7.0, 13.0, 9.0]) {
            assert!((side - expected).abs() < 0.01, "{sides:?}");
        }
    }

    #[test]
    fn an_icon_that_would_look_wrong_is_refused() {
        for (svg, error) in [
            ("<svg/>", "no path"),
            ("<svg><circle r='1'/></svg>", "<circle is not supported, only paths are"),
            ("<svg><path fill='none' d='M 1 1 L 2 2'/></svg>", "a path lacks stroke-linejoin"),
            ("<svg><path fill='#000' d='M 1 1 L 2 2'/></svg>", "a path is filled"),
        ] {
            assert_eq!(outline(svg).unwrap_err().to_string(), error);
        }
    }
}
