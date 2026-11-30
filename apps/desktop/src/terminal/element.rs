//! Draws a terminal's screen: cell backgrounds, the selection, text, the characters drawn as
//! shapes (see `glyphs`) and the cursor.
//!
//! Positions are worked out in device pixels and snapped to whole ones, so cell backgrounds and
//! drawn lines of neighbouring cells meet without seams at any display scale. Text goes on a
//! cell grid as well: plain ASCII in runs, every other character on its own at its column, so
//! a fallback font with other widths cannot push the following columns out of line.

use std::cell::Cell;
use std::rc::Rc;

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor};
use gpui_kit::*;

use super::TerminalView;
use super::colors::{Hex, Resolver, mix};
use super::glyphs::{self, Shape};
use super::scrollbar;
use crate::theme::{self, Look, size};

/// Where the cells were drawn, for mapping the mouse onto them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub origin: Point<Pixels>,
    pub cell_width: f32,
    pub line_height: f32,
}

pub struct TerminalElement {
    view: Entity<TerminalView>,
    layout: Rc<Cell<Option<Layout>>>,
    focus: FocusHandle,
    focused: bool,
}

impl TerminalElement {
    pub fn new(
        view: Entity<TerminalView>,
        layout: Rc<Cell<Option<Layout>>>,
        focus: FocusHandle,
        focused: bool,
    ) -> Self {
        TerminalElement { view, layout, focus, focused }
    }
}

#[derive(Clone, PartialEq)]
struct Style {
    fg: Hex,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
}

struct Chunk {
    row: usize,
    col: usize,
    text: String,
    style: Style,
}

pub struct Prepared {
    background: Hsla,
    rects: Vec<(Bounds<Pixels>, Hsla)>,
    lines: Vec<(Point<Pixels>, ShapedLine)>,
    shapes: Vec<(Point<Pixels>, Shape, Hsla)>,
    cursor: Option<PaintQuad>,
    /// Underlines of the link under the pointer and the scrollbar thumb, drawn last.
    overlays: Vec<PaintQuad>,
    line_height: Pixels,
    /// When this frame's layout began, for `DEVBENCH_TIMING`.
    started: std::time::Instant,
}

/// The grid in device pixels.
struct Grid {
    scale: f32,
    x0: f32,
    y0: f32,
    cell: f32,
    line: f32,
}

impl Grid {
    fn x(&self, col: usize) -> f32 {
        (self.x0 + col as f32 * self.cell).round()
    }
    fn y(&self, row: usize) -> f32 {
        self.y0 + row as f32 * self.line
    }
    /// Device pixels to a GPUI rectangle.
    fn bounds(&self, x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x / self.scale), px(y / self.scale)), size(px(w / self.scale), px(h / self.scale)))
    }
    fn cells(&self, row: usize, col: usize, width: usize) -> Bounds<Pixels> {
        let (x0, x1) = (self.x(col), self.x(col + width));
        self.bounds(x0, self.y(row), x1 - x0, self.line)
    }
}

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepared;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = gpui_kit::Style {
            size: Size { width: relative(1.).into(), height: relative(1.).into() },
            ..Default::default()
        };
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepared {
        let started = std::time::Instant::now();
        let look = Look::get(cx).clone();
        let palette = look.palette.terminal;
        let scale = window.scale_factor();
        let font_size = size::TERMINAL_FONT;
        let base_font = Font {
            family: look.fonts.mono.clone(),
            features: FontFeatures::disable_ligatures(),
            fallbacks: None,
            weight: FontWeight::NORMAL,
            style: FontStyle::Normal,
        };
        let text_system = window.text_system().clone();
        let font_id = text_system.resolve_font(&base_font);
        let cell_width = text_system
            .advance(font_id, font_size, 'm')
            .map(|s| f32::from(s.width))
            .unwrap_or(f32::from(font_size) * 0.6);
        let line_dev = (f32::from(font_size) * size::TERMINAL_LINE * scale).round().max(1.);
        let pad = f32::from(size::TERMINAL_PADDING);
        let grid = Grid {
            scale,
            x0: ((f32::from(bounds.origin.x) + pad) * scale).round(),
            y0: ((f32::from(bounds.origin.y) + pad) * scale).round(),
            cell: cell_width * scale,
            line: line_dev,
        };
        let cols = (((f32::from(bounds.size.width) - 2. * pad) * scale / grid.cell).floor() as usize).clamp(2, 1000);
        let rows = (((f32::from(bounds.size.height) - 2. * pad) * scale / grid.line).floor() as usize).clamp(1, 500);
        self.layout.set(Some(Layout {
            origin: point(px(grid.x0 / scale), px(grid.y0 / scale)),
            cell_width,
            line_height: line_dev / scale,
        }));
        self.view.update(cx, |view, cx| view.set_grid(cols as u16, rows as u16, cx));

        let view = self.view.read(cx);
        let term = &view.term;
        let content = term.renderable_content();
        let resolver = Resolver { palette: &palette, overrides: content.colors };
        let default_bg = resolver.named(NamedColor::Background);
        let cursor_color = resolver.named(NamedColor::Cursor);
        let display_offset = content.display_offset as i32;
        let screen_rows = term.screen_lines();
        let selection = content.selection;
        let cursor = content.cursor;
        let cursor_row = cursor.point.line.0 + display_offset;
        let block_cursor = self.focused && cursor.shape == CursorShape::Block;

        let mut rects: Vec<(Bounds<Pixels>, Hsla)> = Vec::new();
        let mut selected: Vec<Bounds<Pixels>> = Vec::new();
        let mut chunks: Vec<Chunk> = Vec::new();
        let mut shapes: Vec<(Point<Pixels>, Shape, Hsla)> = Vec::new();
        // The background span being built: row, first column, end column, colour.
        let mut span: Option<(usize, usize, usize, Hex)> = None;
        let mut sel_span: Option<(usize, usize, usize)> = None;
        let thin = scale.round().max(1.);

        for indexed in content.display_iter {
            let row = indexed.point.line.0 + display_offset;
            if row < 0 || row as usize >= screen_rows {
                continue;
            }
            let row = row as usize;
            let col = indexed.point.column.0;
            let cell = indexed.cell;
            let flags = cell.flags;

            let mut fg = resolver.resolve(cell.fg);
            let mut bg = resolver.resolve(cell.bg);
            if flags.contains(Flags::DIM) {
                fg = mix(fg, default_bg, 0.35);
            }
            if flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if flags.contains(Flags::HIDDEN) {
                fg = bg;
            }
            let is_cursor = block_cursor && row as i32 == cursor_row && col == cursor.point.column.0;
            if is_cursor {
                bg = cursor_color;
                fg = if cell.bg == Color::Named(NamedColor::Background) {
                    default_bg
                } else {
                    resolver.resolve(cell.bg)
                };
            }

            // Backgrounds, merged along the row.
            if bg != default_bg {
                match &mut span {
                    Some((r, _, end, c)) if *r == row && *end == col && *c == bg => *end = col + 1,
                    _ => {
                        if let Some((r, start, end, c)) = span.take() {
                            rects.push((grid.cells(r, start, end - start), theme::color(c)));
                        }
                        span = Some((row, col, col + 1, bg));
                    }
                }
            }
            if selection.is_some_and(|s| s.contains(indexed.point)) {
                match &mut sel_span {
                    Some((r, _, end)) if *r == row && *end == col => *end = col + 1,
                    _ => {
                        if let Some((r, start, end)) = sel_span.take() {
                            selected.push(grid.cells(r, start, end - start));
                        }
                        sel_span = Some((row, col, col + 1));
                    }
                }
            }

            if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let c = cell.c;
            let style = Style {
                fg,
                bold: flags.contains(Flags::BOLD),
                italic: flags.contains(Flags::ITALIC),
                underline: flags.intersects(Flags::ALL_UNDERLINES),
                strike: flags.contains(Flags::STRIKEOUT),
            };
            let decorated = style.underline || style.strike;
            if glyphs::is_drawn(c) {
                let (x0, x1) = (grid.x(col), grid.x(col + 1));
                let origin = point(px(x0 / scale), px(grid.y(row) / scale));
                for shape in glyphs::shapes(c, x1 - x0, grid.line, thin).unwrap_or_default() {
                    shapes.push((origin, shape, theme::color(fg)));
                }
                continue;
            }
            let blank = (c == ' ' || c == '\t') && !decorated;
            let ascii = c.is_ascii() && !c.is_ascii_control() && cell.zerowidth().is_none();
            // Plain ASCII joins the run before it, spaces included, so a line of words is one run.
            if (ascii || blank)
                && let Some(last) = chunks.last_mut()
                && last.row == row
                && (last.style == style || blank)
                && last.text.is_ascii()
                && last.col + last.text.len() == col
            {
                last.text.push(if blank { ' ' } else { c });
                continue;
            }
            if blank {
                continue;
            }
            let mut text = String::from(if c == '\t' { ' ' } else { c });
            if let Some(zw) = cell.zerowidth() {
                text.extend(zw);
            }
            // A non-ASCII character stands alone: the check above never extends a run that is
            // not plain ASCII.
            chunks.push(Chunk { row, col, text, style });
        }
        if let Some((r, start, end, c)) = span {
            rects.push((grid.cells(r, start, end - start), theme::color(c)));
        }
        if let Some((r, start, end)) = sel_span {
            selected.push(grid.cells(r, start, end - start));
        }
        let selection_color: Hsla = palette.selection.into();
        rects.extend(selected.into_iter().map(|b| (b, selection_color)));

        // Shaping is cached per text, so unchanged rows cost little from frame to frame.
        let lines = chunks
            .into_iter()
            .filter_map(|mut chunk| {
                chunk.text.truncate(chunk.text.trim_end().len());
                (!chunk.text.is_empty()).then_some(chunk)
            })
            .map(|chunk| {
                let font = Font {
                    weight: if chunk.style.bold { FontWeight::BOLD } else { FontWeight::NORMAL },
                    style: if chunk.style.italic { FontStyle::Italic } else { FontStyle::Normal },
                    ..base_font.clone()
                };
                let color = theme::color(chunk.style.fg);
                let run = TextRun {
                    len: chunk.text.len(),
                    font,
                    color,
                    background_color: None,
                    underline: chunk.style.underline.then_some(UnderlineStyle {
                        thickness: px(1.),
                        color: Some(color),
                        wavy: false,
                    }),
                    strikethrough: chunk
                        .style
                        .strike
                        .then_some(StrikethroughStyle { thickness: px(1.), color: Some(color) }),
                };
                let shaped = text_system.shape_line(chunk.text.into(), font_size, &[run], None);
                let origin = point(px(grid.x(chunk.col) / scale), px(grid.y(chunk.row) / scale));
                (origin, shaped)
            })
            .collect();

        let cursor_quad = (cursor_row >= 0
            && (cursor_row as usize) < screen_rows
            && cursor.shape != CursorShape::Hidden)
            .then(|| {
                let (row, col) = (cursor_row as usize, cursor.point.column.0);
                let cell = grid.cells(row, col, 1);
                let color = theme::color(cursor_color);
                match cursor.shape {
                    CursorShape::Block if self.focused => None, // drawn as the cell's background
                    CursorShape::Beam => {
                        Some(fill(Bounds::new(cell.origin, size(px(thin.max(2.) / scale), cell.size.height)), color))
                    }
                    CursorShape::Underline => {
                        let h = px(thin.max(2.) / scale);
                        Some(fill(
                            Bounds::new(point(cell.origin.x, cell.bottom() - h), size(cell.size.width, h)),
                            color,
                        ))
                    }
                    _ => Some(outline(cell, color, BorderStyle::Solid)),
                }
            })
            .flatten();
        if block_cursor && cursor_row >= 0 && (cursor_row as usize) < screen_rows {
            let cell = grid.cells(cursor_row as usize, cursor.point.column.0, 1);
            rects.push((cell, theme::color(cursor_color)));
        }

        let mut overlays = Vec::new();
        if let Some(link) = &view.link {
            let color = theme::color(palette.foreground);
            for p in &link.cells {
                let row = p.line.0 + display_offset;
                if row < 0 || row as usize >= screen_rows {
                    continue;
                }
                let cell = grid.cells(row as usize, p.column.0, 1);
                let h = px(thin / scale);
                overlays
                    .push(fill(Bounds::new(point(cell.origin.x, cell.bottom() - h), size(cell.size.width, h)), color));
            }
        }
        if view.scrollbar_visible() {
            let track_top = grid.y(0);
            let track = grid.line * screen_rows as f32;
            let history = term.grid().history_size();
            if let Some((top, length)) = scrollbar::thumb(history, screen_rows, display_offset as usize, track) {
                let width = (4. * scale).round();
                let right = ((f32::from(bounds.right()) - 4.) * scale).round();
                let thumb = grid.bounds(right - width, track_top + top, width, length);
                overlays.push(quad(
                    thumb,
                    px(width / scale / 2.),
                    theme::color(look.palette.scrollbar),
                    px(0.),
                    transparent_black(),
                    BorderStyle::Solid,
                ));
            }
        }

        Prepared {
            background: theme::color(default_bg),
            rects,
            lines,
            shapes,
            cursor: cursor_quad,
            overlays,
            line_height: px(line_dev / scale),
            started,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        prepared: &mut Prepared,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.handle_input(&self.focus, ElementInputHandler::new(bounds, self.view.clone()), cx);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            window.paint_quad(fill(bounds, prepared.background));
            for (b, color) in &prepared.rects {
                window.paint_quad(fill(*b, *color));
            }
            for (origin, line) in &prepared.lines {
                let _ = line.paint(*origin, prepared.line_height, TextAlign::Left, None, window, cx);
            }
            for (origin, shape, color) in &prepared.shapes {
                paint_shape(*origin, shape, *color, window);
            }
            if let Some(cursor) = prepared.cursor.take() {
                window.paint_quad(cursor);
            }
            for overlay in prepared.overlays.drain(..) {
                window.paint_quad(overlay);
            }
        });
        crate::timing::frame(prepared.started.elapsed());
    }
}

fn paint_shape(origin: Point<Pixels>, shape: &Shape, color: Hsla, window: &mut Window) {
    let scale = window.scale_factor();
    let at = |x: f32, y: f32| point(origin.x + px(x / scale), origin.y + px(y / scale));
    match *shape {
        Shape::Rect { x, y, w, h, alpha } => {
            let bounds = Bounds::new(at(x, y), size(px(w / scale), px(h / scale)));
            window.paint_quad(fill(bounds, Hsla { a: color.a * alpha, ..color }));
        }
        Shape::Arc { from, to, radius, width, clockwise } => {
            let mut path = PathBuilder::stroke(px(width / scale));
            path.move_to(at(from.0, from.1));
            path.arc_to(point(px(radius / scale), px(radius / scale)), px(0.), false, clockwise, at(to.0, to.1));
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        }
        Shape::Line { from, to, width } => {
            let mut path = PathBuilder::stroke(px(width / scale));
            path.move_to(at(from.0, from.1));
            path.line_to(at(to.0, to.1));
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        }
    }
}
