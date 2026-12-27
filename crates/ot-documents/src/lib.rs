//! Чернетки документів для великогабаритних перевезень.
//!
//! **Це не офіційні бланки.** Кожен документ має позначку «ЧЕРНЕТКА» і місця для підпису,
//! які заповнює сам заявник (власноруч або КЕП). Подає документи до органів теж заявник.

pub mod docx;
pub mod model;
pub mod svg;
pub mod templates;
pub mod viewer;

pub use model::{Block, Document};
pub use templates::{build_all, DocContext};
