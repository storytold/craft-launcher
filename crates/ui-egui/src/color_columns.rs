//! The columns the theme editor's colours stand in under Fine-tune (`settings_theme_colors`).
//!
//! Invariants: every group stands in the same columns, and each column is as wide as its longest name,
//! so a name is cut only where it is wider than the whole room.

/// The widths of the columns in `room`, `gap` apart: as many as hold what each group `needs` for its
/// colours, dealt out line by line. The room left over is shared among them.
pub(crate) fn columns(room: f32, gap: f32, needs: &[Vec<f32>]) -> Vec<f32> {
    let most = needs.iter().map(Vec::len).max().unwrap_or(0);
    for count in (2..=most).rev() {
        let widest = |column: usize| needs.iter().flat_map(|group| group.iter().skip(column).step_by(count)).copied().fold(0.0, f32::max);
        let widths: Vec<f32> = (0..count).map(widest).collect();
        let spare = room - widths.iter().sum::<f32>() - (count - 1) as f32 * gap;
        if spare >= 0.0 {
            let share = (spare / count as f32).floor();
            return widths.into_iter().map(|width| width + share).collect();
        }
    }
    vec![room.max(0.0)]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each colour has the width its name needs, inside the room, down to one column.
    #[test]
    fn names_fit_their_columns_and_the_columns_the_room() {
        let needs = [vec![116.0, 84.0, 80.0, 136.0, 90.0, 82.0, 70.0], vec![88.0, 92.0, 70.0, 60.0]];
        let mut before = 0;
        for room in [140.0_f32, 240.0, 300.0, 466.0, 760.0, 1200.0] {
            let widths = columns(room, 8.0, &needs);
            assert!(widths.iter().sum::<f32>() + (widths.len() - 1) as f32 * 8.0 <= room, "{room}: {widths:?}");
            for group in &needs {
                assert!(group.iter().enumerate().all(|(i, &need)| widths[i % widths.len()] >= need), "{room}: {widths:?}");
            }
            assert!(widths.len() >= before, "{room}: more room, fewer columns");
            before = widths.len();
        }
        assert!(before > 1);
    }
}
