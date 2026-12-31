//! Density (Settings > Appearance: Compact or Comfortable): how much room controls, rows and
//! boxes get, across the whole launcher.
//!
//! The setting is applied in one place: [`set`] stores the chosen [`Density`] on the egui context
//! and writes its spacing into every style. Pages never read the setting themselves. They ask for
//! a height or a margin here ([`control_h`], [`row_h`], [`box_margin`], ...), so one choice
//! changes buttons, rows, Settings, dialogs, cards and tables together.
//!
//! Spacing (Settings > Appearance > Layout) widens or narrows the gaps of either density: between
//! widgets, between blocks, and inside boxes ([`Density::spaced`]). It is the launcher's own
//! setting: suite theme files have no spacing key yet.
//!
//! Invariants: every Compact value is smaller than (or equal to) its Comfortable value at the same
//! spacing, and a context that was never given a density is Comfortable at 100 % spacing.

use egui::{Context, Margin, Ui, Vec2, vec2};

/// The room one density gives. Read it with [`Density::get`]; do not build one by hand.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Density {
    pub compact: bool,
    /// Height of buttons, inputs and filter cells.
    pub control_h: f32,
    /// Height of the buttons in a table row.
    pub table_control_h: f32,
    /// What a control with a height of its own (a toolbar control, a Settings choice) is shorter by.
    pub control_trim: f32,
    /// What a fixed row (a table row, a row of a Settings list) is shorter by.
    pub row_trim: f32,
    /// What a catalogue card is shorter by.
    pub card_trim: f32,
    /// egui's gap between widgets.
    pub item_spacing: Vec2,
    /// egui's padding inside a button.
    pub button_padding: Vec2,
    /// Padding inside a hairline box: a group of settings, a feature, a release fact.
    pub box_margin: Margin,
    /// The gap between blocks of content inside a box.
    pub block_gap: f32,
}

impl Density {
    pub const COMFORTABLE: Self = Self {
        compact: false,
        control_h: 34.0,
        table_control_h: 30.0,
        control_trim: 0.0,
        row_trim: 0.0,
        card_trim: 0.0,
        item_spacing: vec2(8.0, 6.0),
        button_padding: vec2(12.0, 6.0),
        box_margin: Margin::symmetric(14, 12),
        block_gap: 10.0,
    };

    pub const COMPACT: Self = Self {
        compact: true,
        control_h: 28.0,
        table_control_h: 26.0,
        control_trim: 6.0,
        row_trim: 10.0,
        card_trim: 12.0,
        item_spacing: vec2(6.0, 4.0),
        button_padding: vec2(10.0, 4.0),
        box_margin: Margin::symmetric(12, 8),
        block_gap: 6.0,
    };

    pub fn of(compact: bool) -> Self {
        if compact { Self::COMPACT } else { Self::COMFORTABLE }
    }

    /// This density with its gaps at `percent` of their size: between widgets, between blocks of
    /// content, and inside boxes. Heights and button padding stay, so controls keep their size.
    pub fn spaced(self, percent: u16) -> Self {
        let f = f32::from(percent.clamp(*SPACING.start(), *SPACING.end())) / 100.0;
        let side = |m: i8| (f32::from(m) * f).round().clamp(0.0, 127.0) as i8;
        let m = self.box_margin;
        Self {
            item_spacing: (self.item_spacing * f).round(),
            box_margin: Margin { left: side(m.left), right: side(m.right), top: side(m.top), bottom: side(m.bottom) },
            block_gap: (self.block_gap * f).round(),
            ..self
        }
    }

    /// The density of this context: Comfortable until [`set`] says otherwise.
    pub fn get(ctx: &Context) -> Self {
        ctx.data(|data| data.get_temp(id())).unwrap_or(Self::COMFORTABLE)
    }

    /// A fixed row height (`comfortable` is its Comfortable height) at this density.
    pub fn row(&self, comfortable: f32) -> f32 {
        comfortable - self.row_trim
    }
}

/// The Spacing setting's range, in percent of each density's own gaps.
pub const SPACING: std::ops::RangeInclusive<u16> = 50..=200;

fn id() -> egui::Id {
    egui::Id::unique("launcher-density")
}

/// Makes `compact` the density of `ctx`, its gaps at `spacing` percent: stores it for
/// [`Density::get`] and writes its spacing into every style. Cheap to call each frame: it does
/// nothing when the density is unchanged.
pub fn set(ctx: &Context, compact: bool, spacing: u16) {
    let density = Density::of(compact).spaced(spacing);
    if ctx.data(|data| data.get_temp::<Density>(id())) == Some(density) {
        return;
    }
    ctx.data_mut(|data| data.insert_temp(id(), density));
    ctx.all_styles_mut(|style| style_spacing(style, &density));
}

/// [`set`] for the pass that is being drawn. `ui` took its style from the context before the
/// density changed and its children copy that style, so the spacing is written into `ui` too
/// whenever `ui` does not have it: the controls that read the style and the ones that ask this
/// module are the same density in every pass.
pub fn apply(ui: &mut Ui, compact: bool, spacing: u16) {
    let density = Density::of(compact).spaced(spacing);
    set(ui.ctx(), compact, spacing);
    if !has_spacing(ui.style(), &density) {
        style_spacing(ui.style_mut(), &density);
    }
}

/// Whether `style` has the spacing [`style_spacing`] writes for `density`.
fn has_spacing(style: &egui::Style, density: &Density) -> bool {
    let spacing = &style.spacing;
    spacing.item_spacing == density.item_spacing && spacing.button_padding == density.button_padding && spacing.interact_size.y == density.control_h
}

/// Writes the spacing of `density` into `style`. `theme::apply` calls this too, so applying the
/// theme again keeps the density.
pub(crate) fn style_spacing(style: &mut egui::Style, density: &Density) {
    style.spacing.item_spacing = density.item_spacing;
    style.spacing.button_padding = density.button_padding;
    style.spacing.interact_size.y = density.control_h;
}

/// Height of buttons, inputs and filter cells.
pub fn control_h(ui: &Ui) -> f32 {
    Density::get(ui.ctx()).control_h
}

/// Height of the buttons in a table row.
pub fn table_control_h(ui: &Ui) -> f32 {
    Density::get(ui.ctx()).table_control_h
}

/// The height of a control that has a height of its own (`comfortable` is its Comfortable height)
/// at the density of `ui`: a toolbar control, a Settings choice.
pub fn sized(ui: &Ui, comfortable: f32) -> f32 {
    comfortable - Density::get(ui.ctx()).control_trim
}

/// A fixed row height (`comfortable` is its Comfortable height) at the density of `ui`.
pub fn row_h(ui: &Ui, comfortable: f32) -> f32 {
    Density::get(ui.ctx()).row(comfortable)
}

/// Padding inside a hairline box.
pub fn box_margin(ui: &Ui) -> Margin {
    Density::get(ui.ctx()).box_margin
}

/// The gap between blocks of content inside a box.
pub fn block_gap(ui: &Ui) -> f32 {
    Density::get(ui.ctx()).block_gap
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_gives_less_room_than_comfortable() {
        let (compact, comfortable) = (Density::COMPACT, Density::COMFORTABLE);
        assert!(compact.control_h < comfortable.control_h);
        assert!(compact.table_control_h < comfortable.table_control_h);
        assert!(compact.control_trim > comfortable.control_trim);
        assert!(compact.row(54.0) < comfortable.row(54.0));
        assert!(compact.card_trim > comfortable.card_trim);
        assert!(compact.item_spacing.x < comfortable.item_spacing.x && compact.item_spacing.y < comfortable.item_spacing.y);
        assert!(compact.button_padding.y < comfortable.button_padding.y);
        assert!(compact.box_margin.sum().y < comfortable.box_margin.sum().y);
        assert!(compact.block_gap < comfortable.block_gap);
    }

    #[test]
    fn a_context_is_comfortable_until_set_and_its_styles_follow() {
        let ctx = Context::default();
        assert_eq!(Density::get(&ctx), Density::COMFORTABLE);
        set(&ctx, false, 100);
        let comfortable = ctx.style_of(egui::Theme::Dark).spacing.interact_size.y;
        set(&ctx, true, 100);
        assert_eq!(Density::get(&ctx), Density::COMPACT);
        assert!(ctx.style_of(egui::Theme::Dark).spacing.interact_size.y < comfortable);
        set(&ctx, false, 100);
        assert_eq!(ctx.style_of(egui::Theme::Dark).spacing.interact_size.y, comfortable);
    }

    #[test]
    fn a_change_reaches_the_ui_of_the_pass_it_happens_in() {
        egui::__run_test_ui(|ui| {
            apply(ui, false, 100);
            let comfortable = ui.spacing().interact_size.y;
            apply(ui, true, 100);
            assert!(ui.spacing().interact_size.y < comfortable, "the Ui drawn in this pass is Compact already");
            assert!(ui.new_child(egui::UiBuilder::new()).spacing().interact_size.y < comfortable, "and so are its children");
        });
    }

    #[test]
    fn a_ui_made_before_the_context_changed_follows_it() {
        egui::__run_test_ui(|ui| {
            apply(ui, false, 100);
            let comfortable = ui.spacing().interact_size.y;
            // The context is Compact already, the Ui is not: `apply` still has the Ui to write.
            set(ui.ctx(), true, 100);
            apply(ui, true, 100);
            assert!(ui.spacing().interact_size.y < comfortable);
        });
    }

    /// More spacing widens every gap and leaves control heights alone, at either density.
    #[test]
    fn spacing_widens_the_gaps_only() {
        for compact in [false, true] {
            let (base, wide, tight) = (Density::of(compact), Density::of(compact).spaced(150), Density::of(compact).spaced(50));
            assert!(wide.item_spacing.x > base.item_spacing.x && tight.item_spacing.x < base.item_spacing.x, "{compact}");
            assert!(wide.block_gap > base.block_gap && tight.block_gap < base.block_gap, "{compact}");
            assert!(wide.box_margin.sum().x > base.box_margin.sum().x, "{compact}");
            assert_eq!((wide.control_h, wide.button_padding), (base.control_h, base.button_padding), "{compact}");
        }
        let ctx = Context::default();
        set(&ctx, false, 150);
        assert!(ctx.style_of(egui::Theme::Dark).spacing.item_spacing.x > Density::COMFORTABLE.item_spacing.x, "the style follows");
    }
}
