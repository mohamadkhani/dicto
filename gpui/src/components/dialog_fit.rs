//! Fit a `gpui_component::Dialog` card inside the main window.
//!
//! The dialog card is laid out in the window area left after the client-side
//! border/shadow (`window_paddings`, 12px on each side on Linux) and starts
//! at `margin_top`, which defaults to a tenth of that area's height. The card
//! is never shrunk to fit: a height taller than the space below `margin_top`
//! runs past the window's lower edge, where it is clipped. [`fit_dialog`]
//! gives the builder a card size and top offset that always stay inside the
//! window, re-read on every render so the card follows the window as it is
//! resized.

use gpui::{Pixels, Window, px};
use gpui_component::window_paddings;

/// Gap left between the card and the window's visible edge, top and bottom.
const DIALOG_EDGE: f32 = 24.;

/// Card size and top offset for one dialog.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DialogFit {
    pub width: Pixels,
    pub height: Pixels,
    pub margin_top: Pixels,
}

/// Size a dialog card for `window`, capped at `max_width` by `max_height`
/// and centred vertically in the space available.
pub fn fit_dialog(window: &Window, max_width: f32, max_height: f32) -> DialogFit {
    let viewport = window.viewport_size();
    let paddings = window_paddings(window);
    let view_w = f32::from(viewport.width) - f32::from(paddings.left) - f32::from(paddings.right);
    let view_h = f32::from(viewport.height) - f32::from(paddings.top) - f32::from(paddings.bottom);
    fit_in_window(view_w, view_h, max_width, max_height)
}

fn fit_in_window(view_w: f32, view_h: f32, max_width: f32, max_height: f32) -> DialogFit {
    let width = (view_w - DIALOG_EDGE * 2.).clamp(0., max_width);
    let height = (view_h - DIALOG_EDGE * 2.).clamp(0., max_height);
    DialogFit {
        width: px(width),
        height: px(height),
        margin_top: px(((view_h - height) / 2.).max(0.)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_window_fits_with_equal_gaps() {
        // Main window interior (main.rs): 920x680.
        let fit = fit_in_window(920., 680., 580., 660.);
        assert_eq!(fit.margin_top, px(24.));
        assert_eq!(fit.width, px(580.));
        assert_eq!(fit.height, px(632.));
        let bottom = f32::from(fit.margin_top) + f32::from(fit.height);
        assert_eq!(bottom, 680. - DIALOG_EDGE);
    }

    #[test]
    fn tall_window_caps_at_max_height_and_centres() {
        let fit = fit_in_window(1600., 1000., 580., 660.);
        assert_eq!(fit.height, px(660.));
        assert_eq!(fit.margin_top, px(170.));
        let bottom = f32::from(fit.margin_top) + f32::from(fit.height);
        assert!(bottom <= 1000. - DIALOG_EDGE);
    }

    #[test]
    fn short_window_shrinks_instead_of_clipping() {
        // Main window minimum size (main.rs): 600x400.
        let fit = fit_in_window(600., 400., 580., 660.);
        assert_eq!(fit.width, px(552.));
        assert_eq!(fit.height, px(352.));
        assert_eq!(fit.margin_top, px(24.));
        let bottom = f32::from(fit.margin_top) + f32::from(fit.height);
        assert!(bottom <= 400. - DIALOG_EDGE);
    }

    #[test]
    fn tiny_window_never_goes_negative() {
        let fit = fit_in_window(20., 20., 580., 660.);
        assert_eq!(fit.width, px(0.));
        assert_eq!(fit.height, px(0.));
        assert!(fit.margin_top >= px(0.));
    }
}

#[cfg(all(test, target_os = "linux"))]
mod window_tests {
    use super::*;
    use gpui::{
        AppContext as _, Context, InteractiveElement as _, IntoElement, ParentElement, Render,
        Styled, TestAppContext, Window, div, px, size,
    };
    use gpui_component::{Root, WindowExt as _};

    struct Host;

    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let dialog_layer = Root::render_dialog_layer(window, cx);
            div().size_full().children(dialog_layer)
        }
    }

    fn open_probe_dialog(window: &mut Window, cx: &mut gpui::App) {
        window.open_dialog(cx, move |dialog, window, _cx| {
            let fit = fit_dialog(window, 580., 660.);
            dialog
                .title(div().child("Settings"))
                .w(fit.width)
                .h(fit.height)
                .margin_top(fit.margin_top)
                .content(|content, _window, _cx| {
                    content.child(div().size_full().debug_selector(|| "fit-probe".to_string()))
                })
        });
    }

    #[gpui::test]
    fn dialog_content_stays_inside_default_window(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        let (_, visual) = cx.add_window_view(|window, cx| {
            let view = cx.new(|_| Host);
            Root::new(view, window, cx)
        });
        visual.simulate_resize(size(px(920.), px(680.)));
        visual.run_until_parked();
        visual.update(|window, cx| open_probe_dialog(window, cx));
        visual.run_until_parked();

        let probe = visual
            .debug_bounds("fit-probe")
            .expect("dialog content rendered");
        let viewport = visual.update(|window, _| window.viewport_size());
        assert!(
            probe.top() >= px(0.) && probe.bottom() <= viewport.height,
            "dialog content leaves the window: {probe:?} in {viewport:?}"
        );
        assert!(
            probe.size.height > px(400.),
            "dialog content collapsed: {probe:?}"
        );

        // The builder re-runs on resize, so the card must follow the smaller
        // window instead of keeping the height it was opened with.
        visual.simulate_resize(size(px(600.), px(400.)));
        visual.run_until_parked();
        let probe = visual
            .debug_bounds("fit-probe")
            .expect("dialog content rendered");
        let viewport = visual.update(|window, _| window.viewport_size());
        assert!(
            probe.top() >= px(0.) && probe.bottom() <= viewport.height,
            "dialog content leaves the resized window: {probe:?} in {viewport:?}"
        );
    }
}
