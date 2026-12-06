//! Product identity and planned catalog membership for the OpenW4 integration base.
//! This module does not authorize packages or alter upstream verification.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Suite {
    Sigma,
    Design,
    Ae,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Product {
    pub suite: Suite,
    pub id: &'static str,
    pub name: &'static str,
    pub repository: &'static str,
    pub applications: &'static [&'static str],
}

impl Suite {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "sigma" => Some(Self::Sigma),
            "design" => Some(Self::Design),
            "ae" => Some(Self::Ae),
            _ => None,
        }
    }

    pub const fn product(self) -> Product {
        match self {
            Self::Sigma => Product {
                suite: self,
                id: "w4-sigma-office",
                name: "SO-Launcher",
                repository: "W4-SigmaOffice/SO-Launcher",
                applications: &["SigmaWriter", "SigmaGrid", "SigmaDisplay", "SigmaPDF"],
            },
            Self::Design => Product {
                suite: self,
                id: "w4-design-office",
                name: "DO-Launcher",
                repository: "W4-DesignOffice/DO-Launcher",
                applications: &[
                    "DesignPDF",
                    "PhotoDesign",
                    "VectorDesign",
                    "VideoDesign",
                    "LightDesign",
                    "MotionDesign",
                    "AnimationDesign",
                    "GraphicDesign",
                    "InterDesign",
                    "PainterDesign",
                    "SoundDesign",
                ],
            },
            Self::Ae => Product {
                suite: self,
                id: "w4-ae-office",
                name: "AEO-Launcher",
                repository: "W4-AEOffice/AEO-Launcher",
                applications: &["AE-CAD", "AE-Solid", "AE-Material"],
            },
        }
    }
}

impl Product {
    /// Membership of a planned display name, not authorization to download or install.
    pub fn contains_application(self, name: &str) -> bool {
        self.applications.contains(&name)
    }
}

#[cfg(test)]
mod tests {
    use super::{Product, Suite};

    const PRODUCTS: [Product; 3] = [Suite::Sigma.product(), Suite::Design.product(), Suite::Ae.product()];

    #[test]
    fn suites_are_disjoint() {
        for (index, product) in PRODUCTS.iter().enumerate() {
            for other in PRODUCTS.iter().skip(index + 1) {
                assert_ne!(product.id, other.id);
                assert_ne!(product.repository, other.repository);
                for app in product.applications {
                    assert!(!other.contains_application(app));
                }
            }
        }
    }

    #[test]
    fn unknown_suite_is_never_selected() {
        for invalid in ["", "artcraft", "all", "Design", "../sigma"] {
            assert_eq!(Suite::parse(invalid), None);
        }
    }

    #[test]
    fn product_membership_is_explicit() {
        assert!(Suite::Design.product().contains_application("VectorDesign"));
        assert!(!Suite::Sigma.product().contains_application("VectorDesign"));
        assert!(!Suite::Ae.product().contains_application("ArtCraft"));
    }
}
