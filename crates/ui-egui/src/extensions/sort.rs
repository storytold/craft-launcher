//! The order the Extensions page lists in: the catalog's own, by name, or by rating. The Filters
//! popover chooses it, as on the Fonts page.
use artcraft_launcher_core::extensions::Listing;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Order {
    /// As craft.ing sent the listings.
    #[default]
    Catalog,
    Name,
    Rating,
}

/// Puts `indices` into `items` in `order`. The sorts are stable, so listings that tie keep the
/// catalog's order. By rating the best comes first, and a listing nobody has rated comes after
/// every rated one.
pub(super) fn arrange_indices(indices: &mut [usize], items: &[Listing], order: Order) {
    match order {
        Order::Catalog => {}
        Order::Name => indices.sort_by_cached_key(|&i| items.get(i).map_or_else(String::new, |item| item.name.to_lowercase())),
        Order::Rating => indices.sort_by(|&a, &b| {
            let ra = items.get(a).and_then(|item| item.details.rating_average);
            let rb = items.get(b).and_then(|item| item.details.rating_average);
            match (ra, rb) {
                (Some(a), Some(b)) => b.total_cmp(&a),
                (a, b) => b.is_some().cmp(&a.is_some()),
            }
        }),
    }
}
