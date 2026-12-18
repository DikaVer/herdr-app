//! App-owned pane grips and drag gestures, independent of header mods.
use super::*;
use crate::layout::Edge;

pub(super) struct PaneDrag {
    pane: String,
    tab: String,
    down: Point<Pixels>,
    /// Where the pointer is now; the ghost follows it.
    at: Point<Pixels>,
    moving: bool,
    /// When the drag started moving; the ghost fades in from here.
    shown: Option<Instant>,
    target: Option<(String, Option<Edge>)>,
    /// How the drop preview reaches the current target.
    glide: Option<Glide>,
}

/// The drop preview's way to its target: it fades in from `born`, when it
/// first appeared, and glides from `from` since `start`, when the target changed.
struct Glide {
    born: Instant,
    from: Option<Bounds<Pixels>>,
    start: Instant,
}

const GHOST_FADE_MS: f32 = 120.;
const GLIDE_MS: f32 = 150.;

/// Cubic ease-out of how far `ms` is into a `total` ms motion, 0 to 1.
fn ease_out(ms: f32, total: f32) -> f32 {
    1. - (1. - (ms / total).clamp(0., 1.)).powi(3)
}

fn since(start: Instant) -> f32 {
    start.elapsed().as_secs_f32() * 1000.
}

fn lerp_bounds(a: Bounds<Pixels>, b: Bounds<Pixels>, e: f32) -> Bounds<Pixels> {
    let l = |x: Pixels, y: Pixels| x + (y - x) * e;
    Bounds::new(point(l(a.origin.x, b.origin.x), l(a.origin.y, b.origin.y)),
        size(l(a.size.width, b.size.width), l(a.size.height, b.size.height)))
}

/// The part of the target pane a drop at `edge` fills.
fn zone_bounds(mut b: Bounds<Pixels>, edge: Option<Edge>) -> Bounds<Pixels> {
    match edge {
        Some(Edge::Left) => b.size.width /= 2.,
        Some(Edge::Right) => { b.size.width /= 2.; b.origin.x += b.size.width; }
        Some(Edge::Top) => b.size.height /= 2.,
        Some(Edge::Bottom) => { b.size.height /= 2.; b.origin.y += b.size.height; }
        None => {}
    }
    b
}

/// The outer quarter of a pane chooses its nearest edge; the middle swaps.
fn drop_zone(bounds: Bounds<Pixels>, at: Point<Pixels>) -> Option<Option<Edge>> {
    if !bounds.contains(&at) || bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
        return None;
    }
    let x = f32::from(at.x - bounds.origin.x) / f32::from(bounds.size.width);
    let y = f32::from(at.y - bounds.origin.y) / f32::from(bounds.size.height);
    let (distance, edge) = [(x, Edge::Left), (1. - x, Edge::Right), (y, Edge::Top), (1. - y, Edge::Bottom)]
        .into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
    Some((distance < 0.25).then_some(edge))
}

/// The widest the drag ghost grows before its title is cut.
const GHOST_MAX_W: f32 = 260.;

/// The top row of a pane without a top header.
const STRIP: f32 = 18.;

fn top_strip(mut bounds: Bounds<Pixels>, row: f32, at: Point<Pixels>) -> bool {
    bounds.size.height = bounds.size.height.min(settings::z(row));
    bounds.contains(&at)
}

fn inherited_movable(root: &Node, id: &str) -> Option<bool> {
    root.path_to(id)?.iter().rev().find_map(|id| root.find(id)?.movable)
}

impl AppWindow {
    pub(super) fn pane_movable(&self, pane: &str) -> bool {
        let Some(tab) = self.model.active_tab() else { return false };
        if tab.zoomed.is_some() || tab.root.panes().len() < 2 || !tab.root.find(pane).is_some_and(Node::is_pane) {
            return false;
        }
        let owner = self.shown_chrome().visible_blocks().into_iter().find(|n| matches!(n.content(), Some(Content::Context { .. })));
        inherited_movable(&tab.root, pane)
            .or_else(|| owner.and_then(|n| inherited_movable(self.shown_chrome(), &n.id)))
            .unwrap_or(true)
    }

    pub(super) fn pane_grip(&self, pane: &str, header: Option<f32>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let row = header.unwrap_or(STRIP).max(STRIP);
        self.pane_grip_rows.borrow_mut().insert(pane.to_owned(), row);
        if !self.pane_movable(pane) { return None; }
        let dragging = self.pane_drag.as_ref().is_some_and(|d| d.pane == pane);
        if self.pane_grip_hover.as_deref() != Some(pane) && !dragging { return None; }
        let pane = pane.to_owned();
        Some(div().id(SharedString::from(format!("grip-{pane}")))
            .absolute().top(settings::z((row - 18.) / 2.)).left(relative(0.5)).ml(-settings::z(14.))
            .w(settings::z(28.)).h(settings::z(18.)).rounded(settings::z(4.))
            .bg(c("background").opacity(0.85))
            .hover(|s| s.bg(c("hover")))
            .flex().flex_col().items_center().justify_center().gap(settings::z(3.)).occlude()
            .group("pane-grip")
            .cursor(if dragging { CursorStyle::ClosedHand } else { CursorStyle::OpenHand })
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                this.pane_press(&pane, ev.position, cx);
                cx.stop_propagation();
            }))
            .children((0..2).map(|_| div().flex().gap(settings::z(3.)).children((0..3).map(|_| div().size(settings::z(2.)).rounded_full()
                .bg(if dragging { c("foreground") } else { c("dim") })
                .group_hover("pane-grip", |s| s.bg(c("foreground")))))))
            .into_any_element())
    }

    fn pane_hover(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let hovered = self.model.active_tab().and_then(|tab| {
            let bounds = self.bounds.borrow();
            let rows = self.pane_grip_rows.borrow();
            tab.shown().visible_blocks().into_iter().find_map(|n| {
                let b = bounds.get(&n.id)?;
                let row = rows.get(&n.id).copied().unwrap_or(STRIP);
                (self.pane_movable(&n.id) && top_strip(*b, row, at)).then(|| n.id.clone())
            })
        });
        if hovered != self.pane_grip_hover {
            self.pane_grip_hover = hovered;
            cx.notify();
        }
    }

    pub(super) fn pane_press(&mut self, pane: &str, at: Point<Pixels>, cx: &mut Context<Self>) {
        if self.pane_movable(pane) {
            self.pane_drag = Some(PaneDrag {
                pane: pane.to_owned(), tab: self.model.active_tab().unwrap().id.clone(),
                down: at, at, moving: false, shown: None, target: None, glide: None,
            });
            cx.notify();
        }
    }

    fn pane_target(&self, at: Point<Pixels>) -> Option<(String, Option<Edge>)> {
        let d = self.pane_drag.as_ref()?;
        let tab = self.model.active_tab().filter(|t| t.id == d.tab && t.zoomed.is_none())?;
        let bounds = self.bounds.borrow();
        tab.shown().visible_blocks().into_iter().filter(|n| n.is_pane() && n.id != d.pane)
            .find_map(|n| Some((n.id.clone(), drop_zone(*bounds.get(&n.id)?, at)?)))
    }

    fn pane_move(&mut self, at: Point<Pixels>, pressed: bool, cx: &mut Context<Self>) {
        let Some(d) = self.pane_drag.as_mut() else { return };
        if !pressed {
            self.cancel_pane_drag(cx);
            return;
        }
        if !d.moving && (at.x - d.down.x).abs().max((at.y - d.down.y).abs()) < settings::z(4.) {
            return;
        }
        let started = !d.moving;
        d.moving = true;
        d.at = at;
        if started {
            d.shown = Some(Instant::now());
        }
        let target = self.pane_target(at);
        let d = self.pane_drag.as_ref().unwrap();
        if target != d.target {
            // Glide from where the preview is drawn now; a fresh one fades in.
            let now = Instant::now();
            let born = d.glide.as_ref().map_or(now, |g| g.born);
            let glide = target.is_some().then(|| Glide { born, from: self.preview_bounds(d), start: now });
            let d = self.pane_drag.as_mut().unwrap();
            (d.target, d.glide) = (target, glide);
        }
        // Mods see `dragging` on panes() only at the start and end, never per move.
        if started {
            self.publish_model(cx);
        }
        cx.notify();
    }

    pub(super) fn cancel_pane_drag(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.pane_drag.take() {
            if d.moving {
                self.publish_model(cx);
            }
            cx.notify();
        }
    }

    /// Whether `pane` is being dragged, as panes() reports it.
    pub(super) fn pane_dragging(&self, pane: &str) -> bool {
        self.pane_drag.as_ref().is_some_and(|d| d.moving && d.pane == pane)
    }

    /// What the ghost shows: the pane's program icon and its title.
    fn pane_label(&self, pane: &str, cx: &App) -> (Option<Value>, String) {
        let Some(node) = self.model.active_tab().and_then(|t| t.root.find(pane)) else { return (None, String::new()) };
        if let Some(Content::Mod { name, .. }) = node.content() {
            return (None, node.title.clone().unwrap_or_else(|| name.clone()));
        }
        let Some(addr) = node.terminal() else { return (None, node.title.clone().unwrap_or_default()) };
        let program = self.program(addr);
        // As the header names it: a given name, else the program (a shell's title is often its path).
        let title = node.title.clone().filter(|t| !t.is_empty())
            .or_else(|| program.get("name").and_then(Value::as_str).map(str::to_owned))
            .or_else(|| self.terms.get(pane).map(|t| t.view.read(cx).title.clone()))
            .unwrap_or_default();
        (Some(program), title)
    }

    /// A small copy of the pane's header beside the pointer, offset so the
    /// cursor and the drop preview stay visible. Near the window's right
    /// edge it moves to the pointer's left, so it is never cut off.
    fn pane_ghost(&self, d: &PaneDrag, viewport: Size<Pixels>, fade: f32, cx: &App) -> AnyElement {
        let (program, title) = self.pane_label(&d.pane, cx);
        let icon = program.as_ref().and_then(|p| {
            let path = p.get("icon")?.as_str()?.to_owned();
            let size = settings::z(14.);
            Some(if p.get("tint").and_then(Value::as_bool).unwrap_or(true) {
                svg().path(path).size(size).flex_none().text_color(c("foreground")).into_any_element()
            } else {
                img(mods::app_dir().join(path)).size(size).flex_none().into_any_element()
            })
        });
        let gap = settings::z(12.);
        let flip = d.at.x + gap + settings::z(GHOST_MAX_W) > viewport.width;
        div().id("pane-ghost").absolute().top(d.at.y + gap)
            .when(flip, |g| g.right(viewport.width - d.at.x + gap)).when(!flip, |g| g.left(d.at.x + gap))
            .h(settings::z(28.)).px(settings::z(10.)).flex().items_center().gap(settings::z(7.))
            .max_w(settings::z(GHOST_MAX_W)).rounded(settings::z(8.))
            .bg(c("popover")).border_1().border_color(c("accent")).shadow_md().opacity(0.9 * fade)
            .text_size(settings::z(12.5)).text_color(c("foreground"))
            .children(icon)
            .child(div().min_w_0().truncate().child(title))
            .into_any_element()
    }

    fn pane_release(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let target = self.pane_target(at);
        let Some(d) = self.pane_drag.take() else { return false };
        if !d.moving {
            cx.notify();
            return true;
        }
        if self.pane_movable(&d.pane)
            && let Some((target, edge)) = target
            && self.model.move_pane(&d.pane, &target, edge)
        {
            self.sync(window, cx);
        }
        self.publish_model(cx);
        cx.defer_in(window, |this, window, cx| this.restore_focus(window, cx));
        cx.notify();
        true
    }

    /// Where the drop preview is drawn now, partway along its glide.
    fn preview_bounds(&self, d: &PaneDrag) -> Option<Bounds<Pixels>> {
        let (id, edge) = d.target.as_ref()?;
        let to = zone_bounds(*self.bounds.borrow().get(id)?, *edge);
        Some(match d.glide.as_ref().and_then(|g| Some((g.from?, g.start))) {
            Some((from, start)) => lerp_bounds(from, to, ease_out(since(start), GLIDE_MS)),
            None => to,
        })
    }

    /// Draws the drop preview, the faded source and the ghost. Only their
    /// fade and glide animate (asking for frames until they settle); the
    /// ghost's position follows the pointer as it is, and on drop or cancel
    /// the layer empties at once.
    pub(super) fn pane_drag_layer(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let viewport = window.viewport_size();
        let mut animating = false;
        let preview = self.pane_drag.as_ref().and_then(|d| {
            let b = self.preview_bounds(d)?;
            let g = d.glide.as_ref()?;
            animating |= since(g.start) < GLIDE_MS || since(g.born) < GHOST_FADE_MS;
            let fade = ease_out(since(g.born), GHOST_FADE_MS);
            Some(div().absolute().left(b.origin.x).top(b.origin.y).w(b.size.width).h(b.size.height).opacity(fade)
                .bg(c("accent").opacity(0.18)).border_2().border_color(c("accent")).into_any_element())
        });
        let moving = self.pane_drag.as_ref().filter(|d| d.moving);
        // The pane's own place fades while it is away, as a dragged tab's does.
        let source = moving.and_then(|d| {
            let b = *self.bounds.borrow().get(&d.pane)?;
            Some(div().absolute().left(b.origin.x).top(b.origin.y).w(b.size.width).h(b.size.height)
                .bg(c("background").opacity(0.6)).into_any_element())
        });
        let ghost = moving.map(|d| {
            let ms = d.shown.map_or(GHOST_FADE_MS, since);
            animating |= ms < GHOST_FADE_MS;
            self.pane_ghost(d, viewport, ease_out(ms, GHOST_FADE_MS), cx)
        });
        if animating {
            window.request_animation_frame();
        }
        let this = cx.entity().downgrade();
        div().id("pane-drag-layer").absolute().inset_0()
            .when(self.pane_drag.is_some(), |d| d.occlude().cursor(CursorStyle::ClosedHand))
            .children(source).children(preview).children(ghost).child(canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let t = this.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = t.update(cx, |this, cx| {
                            this.pane_hover(ev.position, cx);
                            this.pane_move(ev.position, ev.pressed_button == Some(MouseButton::Left), cx);
                        });
                    }
                });
                let t = this.clone();
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && ev.button == MouseButton::Left
                        && t.update(cx, |this, cx| this.pane_release(ev.position, window, cx)).unwrap_or(false)
                    { cx.stop_propagation(); }
                });
            },
        ).absolute().size_full()).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{GLIDE_MS, STRIP, drop_zone, ease_out, inherited_movable, lerp_bounds, top_strip, zone_bounds};
    use crate::layout::{Axis, Content, Edge, Node};
    use gpui::{Bounds, point, px, size};
    #[test]
    fn zones_are_relative_to_the_pane_and_outside_cancels() {
        let b = Bounds::new(point(px(100.), px(200.)), size(px(800.), px(400.)));
        for (x, y, expected) in [(500., 400., Some(None)), (110., 400., Some(Some(Edge::Left))),
            (890., 400., Some(Some(Edge::Right))), (500., 210., Some(Some(Edge::Top))),
            (500., 590., Some(Some(Edge::Bottom))), (99., 400., None)] {
            assert_eq!(drop_zone(b, point(px(x), px(y))), expected);
        }
    }
    #[test]
    fn ease_out_starts_fast_and_settles_at_the_end() {
        assert_eq!(ease_out(0., GLIDE_MS), 0.);
        assert!(ease_out(GLIDE_MS / 2., GLIDE_MS) > 0.8);
        assert_eq!(ease_out(GLIDE_MS, GLIDE_MS), 1.);
        assert_eq!(ease_out(GLIDE_MS * 4., GLIDE_MS), 1.);
        assert_eq!(ease_out(-5., GLIDE_MS), 0.);
    }
    #[test]
    fn preview_glides_between_zones() {
        let pane = Bounds::new(point(px(100.), px(200.)), size(px(800.), px(400.)));
        let (left, right) = (zone_bounds(pane, Some(Edge::Left)), zone_bounds(pane, Some(Edge::Right)));
        assert_eq!(right, Bounds::new(point(px(500.), px(200.)), size(px(400.), px(400.))));
        assert_eq!(lerp_bounds(left, right, 0.), left);
        assert_eq!(lerp_bounds(left, right, 1.), right);
        let whole = zone_bounds(pane, None);
        assert_eq!(lerp_bounds(left, whole, 0.5), Bounds::new(point(px(100.), px(200.)), size(px(600.), px(400.))));
    }
    #[test]
    fn hover_strip_is_only_the_panes_top_edge() {
        let b = Bounds::new(point(px(100.), px(200.)), size(px(800.), px(400.)));
        assert!(top_strip(b, STRIP, point(px(110.), px(201.))));
        assert!(!top_strip(b, STRIP, point(px(110.), px(250.))));
        assert!(!top_strip(b, STRIP, point(px(99.), px(201.))));
        assert!(!top_strip(b, STRIP, point(px(500.), px(199.))));
        // A 40px top header is the whole row.
        assert!(top_strip(b, 40., point(px(110.), px(235.))));
        assert!(!top_strip(b, 40., point(px(110.), px(245.))));
    }
    #[test]
    fn movable_uses_the_nearest_explicit_ancestor() {
        let mut root = Node::container("root", Axis::Row, vec![Node::container("inner", Axis::Column,
            vec![Node::block("pane", Content::Terminal { terminal: "t1".into() })])]);
        assert_eq!(inherited_movable(&root, "pane"), None);
        root.movable = Some(false);
        assert_eq!(inherited_movable(&root, "pane"), Some(false));
        root.find_mut("inner").unwrap().movable = Some(true);
        assert_eq!(inherited_movable(&root, "pane"), Some(true));
    }
}
