//! English unless French was chosen in the settings. Both texts stand side by side where they are used.
use std::sync::atomic::{AtomicBool, Ordering};

static FRENCH: AtomicBool = AtomicBool::new(false);

pub fn french() -> bool {
    FRENCH.load(Ordering::Relaxed)
}
pub fn set_french(on: bool) {
    FRENCH.store(on, Ordering::Relaxed);
}
pub fn tr(english: &'static str, french: &'static str) -> &'static str {
    if self::french() { french } else { english }
}
/// `format!` with the English text, then the French one.
macro_rules! trf {
    ($en:literal, $fr:literal $($rest:tt)*) => {
        if $crate::lang::french() { format!($fr $($rest)*) } else { format!($en $($rest)*) }
    };
}
pub(crate) use trf;
